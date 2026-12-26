//! Icons of the MPR window.

use super::bar::Arrangement;
use crate::theme::{Symbol, icon_stroke};
use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Undo,
    Redo,
    Fit,
    Reset,
    Text,
    TurnOne,
    Levels,
    Move,
    Zoom,
    Next,
    Turn,
    Views(Arrangement),
    Axis,
    MousePosition,
    SyncZoom,
    Measure,
    File,
}

impl Symbol for Icon {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let stroke = icon_stroke(color);
        let at = |x: f32, y: f32| center + vec2(x, y);
        let line = |points: &[Pos2]| {
            painter.add(Shape::line(points.to_vec(), stroke));
        };
        let filled = |points: Vec<Pos2>| {
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
        };
        let frame = Rect::from_center_size(center, vec2(15.0, 13.0));
        let back = |side: f32| {
            line(&[
                at(-5.0 * side, -2.0),
                at(2.0 * side, -2.0),
                at(5.5 * side, 0.5),
                at(5.5 * side, 3.0),
                at(2.0 * side, 5.5),
                at(-2.0 * side, 5.5),
            ]);
            filled(vec![
                at(-7.5 * side, -2.0),
                at(-3.0 * side, -5.5),
                at(-3.0 * side, 1.5),
            ]);
        };
        match self {
            Self::Undo => back(1.0),
            Self::Redo => back(-1.0),
            Self::Fit => {
                painter.rect_stroke(frame, 1.0, stroke, StrokeKind::Middle);
                painter.rect_filled(frame.shrink2(vec2(4.0, 3.5)), 0.0, color);
            }
            Self::Reset => {
                line(&[at(-6.5, 0.0), at(6.5, 0.0)]);
                line(&[at(0.0, -6.5), at(0.0, 6.5)]);
                painter.circle_stroke(center, 4.0, stroke);
            }
            Self::Text => {
                line(&[at(-5.5, -5.0), at(5.5, -5.0)]);
                line(&[at(0.0, -5.0), at(0.0, 6.0)]);
            }
            Self::TurnOne => {
                painter.extend(Shape::dashed_line(
                    &[at(0.0, -7.0), at(0.0, 7.0)],
                    stroke,
                    2.0,
                    2.0,
                ));
                line(&[at(-7.0, 4.0), at(7.0, -4.0)]);
            }
            Self::Levels => {
                // Bright and dark, and an arrow in each direction of the drag.
                painter.circle_stroke(at(-2.0, 2.0), 4.6, stroke);
                let half = (0..=12).map(|i| {
                    let a = (90.0 + 15.0 * i as f32).to_radians();
                    at(-2.0 + 4.6 * a.cos(), 2.0 + 4.6 * a.sin())
                });
                filled(half.collect());
                line(&[at(5.5, 6.0), at(5.5, -5.0)]);
                filled(vec![at(5.5, -7.5), at(3.3, -4.0), at(7.7, -4.0)]);
            }
            Self::Move => {
                for (x, y) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                    line(&[at(0.0, 0.0), at(5.0 * x, 5.0 * y)]);
                    let side = |s: f32| at(4.4 * x + 2.2 * s * y, 4.4 * y + 2.2 * s * x);
                    filled(vec![at(7.6 * x, 7.6 * y), side(1.0), side(-1.0)]);
                }
            }
            Self::Turn => {
                // Three quarters of a circle, with the way.
                let round = (0..=18).map(|i| {
                    let a = (-60.0 + 15.0 * i as f32).to_radians();
                    at(5.8 * a.cos(), 5.8 * a.sin())
                });
                line(&round.collect::<Vec<_>>());
                filled(vec![at(-0.4, -8.6), at(4.6, -5.2), at(-0.6, -2.4)]);
            }
            Self::Zoom => glass(painter, center, stroke, color),
            Self::Next => {
                // A pile of slices, and the way through it.
                for y in [-4.5, -0.5, 3.5] {
                    line(&[
                        at(-7.0, y + 1.5),
                        at(-3.0, y - 1.8),
                        at(4.0, y - 1.8),
                        at(0.0, y + 1.5),
                        at(-7.0, y + 1.5),
                    ]);
                }
                line(&[at(6.4, -6.0), at(6.4, 4.0)]);
                filled(vec![at(6.4, 7.0), at(4.4, 3.6), at(8.4, 3.6)]);
            }
            Self::Views(how) => {
                painter.rect_stroke(frame, 1.0, stroke, StrokeKind::Middle);
                match how {
                    Arrangement::Main => {
                        line(&[at(2.0, -6.5), at(2.0, 6.5)]);
                        line(&[at(2.0, 0.0), at(7.5, 0.0)]);
                    }
                    Arrangement::Normal => {
                        line(&[at(0.0, -6.5), at(0.0, 6.5)]);
                        line(&[at(-7.5, 0.0), at(0.0, 0.0)]);
                    }
                    Arrangement::Horizontal => {
                        for y in [-2.2, 2.2] {
                            line(&[at(-7.5, y), at(7.5, y)]);
                        }
                    }
                    Arrangement::Vertical => {
                        for x in [-2.5, 2.5] {
                            line(&[at(x, -6.5), at(x, 6.5)]);
                        }
                    }
                }
            }
            Self::Axis => {
                painter.rect_stroke(frame, 1.0, stroke, StrokeKind::Middle);
                line(&[at(-6.0, 2.5), at(6.0, -2.5)]);
                line(&[at(-2.2, -5.5), at(2.2, 5.5)]);
            }
            Self::MousePosition => {
                line(&[at(-7.0, 0.0), at(3.0, 0.0)]);
                line(&[at(-3.0, -7.0), at(-3.0, 5.0)]);
                painter.circle_filled(at(-3.0, 0.0), 2.4, color);
                let tip = at(1.0, 0.5);
                filled(vec![tip, tip + vec2(5.6, 5.4), tip + vec2(0.2, 7.2)]);
            }
            Self::File => {
                // An image that goes into a pile.
                painter.rect_stroke(
                    Rect::from_center_size(at(0.0, -2.5), vec2(11.0, 8.0)),
                    1.0,
                    stroke,
                    StrokeKind::Middle,
                );
                line(&[at(-7.5, 4.0), at(7.5, 4.0)]);
                line(&[at(-7.5, 7.0), at(7.5, 7.0)]);
            }
            Self::Measure => {
                // A ruler that lies aslant.
                line(&[
                    at(-7.0, 3.0),
                    at(3.0, -7.0),
                    at(7.0, -3.0),
                    at(-3.0, 7.0),
                    at(-7.0, 3.0),
                ]);
                for i in [-3.0, 0.0, 3.0] {
                    line(&[at(-2.0 + i, -2.0 - i), at(-0.2 + i, -0.2 - i)]);
                }
            }
            Self::SyncZoom => {
                let small = |x: f32, y: f32| glass(painter, center + vec2(x, y), stroke, color);
                painter.circle_stroke(at(-4.2, -3.2), 2.9, stroke);
                small(2.2, 1.4);
            }
        }
    }
}

/// A magnifying glass.
fn glass(painter: &Painter, center: Pos2, stroke: Stroke, color: Color32) {
    let at = |x: f32, y: f32| center + vec2(x, y);
    painter.circle_stroke(at(-1.4, -1.4), 4.4, stroke);
    painter.line_segment([at(1.8, 1.8), at(6.0, 6.0)], Stroke::new(2.0, color));
}
