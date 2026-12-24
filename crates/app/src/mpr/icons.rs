//! Icons of the MPR window.

use crate::theme::{Symbol, icon_stroke};
use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Undo,
    Redo,
    Fit,
    Reset,
    Invert,
    Text,
    TurnOne,
    OwnWindow,
    Dock,
    Play,
    Pause,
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
            Self::Invert => {
                painter.circle_stroke(center, 6.5, stroke);
                let arc = (0..=12).map(|i| {
                    let a = (-90.0 + 15.0 * i as f32).to_radians();
                    at(6.5 * a.cos(), 6.5 * a.sin())
                });
                filled(arc.collect());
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
            Self::OwnWindow => {
                painter.rect_stroke(frame, 1.0, stroke, StrokeKind::Middle);
                line(&[at(-3.0, 3.0), at(3.5, -3.0)]);
                line(&[at(-0.5, -3.0), at(3.5, -3.0), at(3.5, 1.0)]);
            }
            Self::Dock => {
                painter.rect_stroke(frame, 1.0, stroke, StrokeKind::Middle);
                line(&[at(3.5, -3.0), at(-3.0, 3.0)]);
                line(&[at(-3.0, -1.0), at(-3.0, 3.0), at(1.0, 3.0)]);
            }
            Self::Play => filled(vec![at(-4.0, -6.0), at(6.0, 0.0), at(-4.0, 6.0)]),
            Self::Pause => {
                for x in [-4.5, 1.5] {
                    let bar = Rect::from_min_size(at(x, -5.5), vec2(3.0, 11.0));
                    painter.rect_filled(bar, 0.0, color);
                }
            }
        }
    }
}
