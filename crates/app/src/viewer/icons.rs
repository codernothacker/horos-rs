//! Icons of the viewer.

use crate::theme::{self, Symbol, icon_stroke};
use eframe::egui::{Align2, Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, vec2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Grid(u32, u32),
    Rotate,
    FlipHorizontal,
    FlipVertical,
    Invert,
    Fit,
    Actual,
    Reset,
    OwnWindow,
    Dock,
    Text,
    Play,
    Stop,
    FullScreen,
    KeyImage,
    Overlay,
    Smooth,
    Help,
    Print,
}

impl Symbol for Icon {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let icon = *self;
        let stroke = icon_stroke(color);
        let at = |x: f32, y: f32| center + vec2(x, y);
        let frame = Rect::from_center_size(center, vec2(15.0, 13.0));
        let open = |points: Vec<Pos2>| {
            painter.add(Shape::line(points, stroke));
        };
        let filled = |points: Vec<Pos2>| {
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
        };
        match icon {
            Icon::Grid(rows, columns) => {
                painter.rect_stroke(frame, 1.0, stroke, StrokeKind::Middle);
                for c in 1..columns {
                    let x = frame.left() + frame.width() * c as f32 / columns as f32;
                    painter.vline(x, frame.y_range(), stroke);
                }
                for r in 1..rows {
                    let y = frame.top() + frame.height() * r as f32 / rows as f32;
                    painter.hline(frame.x_range(), y, stroke);
                }
            }
            Icon::Rotate => {
                let arc = |i: i32| {
                    let a = (-60.0 + 28.0 * i as f32).to_radians();
                    at(6.0 * a.cos(), 6.0 * a.sin())
                };
                open((0..=10).map(arc).collect());
                filled(vec![at(-1.0, -6.6), at(4.6, -8.2), at(4.4, -2.6)]);
            }
            Icon::FlipHorizontal => {
                painter.add(Shape::dashed_line(
                    &[at(0.0, -7.0), at(0.0, 7.0)],
                    stroke,
                    2.0,
                    2.0,
                ));
                filled(vec![at(-2.5, -5.0), at(-2.5, 5.0), at(-8.0, 5.0)]);
                painter.add(Shape::closed_line(
                    vec![at(2.5, -5.0), at(2.5, 5.0), at(8.0, 5.0)],
                    stroke,
                ));
            }
            Icon::FlipVertical => {
                painter.add(Shape::dashed_line(
                    &[at(-7.5, 0.0), at(7.5, 0.0)],
                    stroke,
                    2.0,
                    2.0,
                ));
                filled(vec![at(-5.0, -2.5), at(5.0, -2.5), at(5.0, -7.5)]);
                painter.add(Shape::closed_line(
                    vec![at(-5.0, 2.5), at(5.0, 2.5), at(5.0, 7.5)],
                    stroke,
                ));
            }
            Icon::Invert => {
                painter.circle_stroke(center, 6.5, stroke);
                let half = |i: i32| {
                    let a = (90.0 + 15.0 * i as f32).to_radians();
                    at(6.5 * a.cos(), 6.5 * a.sin())
                };
                filled((0..=12).map(half).collect());
            }
            Icon::Fit => {
                for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                    open(vec![
                        at(7.0 * sx, 2.5 * sy),
                        at(7.0 * sx, 6.0 * sy),
                        at(3.0 * sx, 6.0 * sy),
                    ]);
                }
            }
            Icon::Actual => {
                painter.text(
                    center,
                    Align2::CENTER_CENTER,
                    "1:1",
                    theme::font(12.0),
                    color,
                );
            }
            Icon::Reset => {
                let arc = |i: i32| {
                    let a = (-120.0 - 28.0 * i as f32).to_radians();
                    at(6.0 * a.cos(), 6.0 * a.sin())
                };
                open((0..=10).map(arc).collect());
                filled(vec![at(1.0, -6.6), at(-4.6, -8.2), at(-4.4, -2.6)]);
                painter.circle_filled(center, 1.6, color);
            }
            Icon::OwnWindow | Icon::Dock => {
                open(vec![
                    at(-1.0, -6.0),
                    at(-7.0, -6.0),
                    at(-7.0, 6.5),
                    at(5.5, 6.5),
                    at(5.5, 1.0),
                ]);
                let (from, to) = (at(-2.0, 1.5), at(6.5, -7.0));
                let (tail, tip) = if icon == Icon::OwnWindow {
                    (from, to)
                } else {
                    (to, from)
                };
                let s = if icon == Icon::OwnWindow { -1.0 } else { 1.0 };
                open(vec![tail, tip]);
                open(vec![
                    tip + vec2(4.5 * s, 0.0),
                    tip,
                    tip - vec2(0.0, 4.5 * s),
                ]);
            }
            Icon::Play => filled(vec![at(-4.0, -6.5), at(7.0, 0.0), at(-4.0, 6.5)]),
            Icon::FullScreen => {
                painter.rect_stroke(frame, 1.0, stroke, StrokeKind::Middle);
                for s in [-1.0, 1.0] {
                    open(vec![at(1.0 * s, -0.8 * s), at(4.8 * s, -3.8 * s)]);
                    open(vec![
                        at(1.8 * s, -3.8 * s),
                        at(4.8 * s, -3.8 * s),
                        at(4.8 * s, -s),
                    ]);
                }
            }
            Icon::KeyImage => {
                let point = |i: i32| {
                    let r = if i % 2 == 0 { 7.5 } else { 3.2 };
                    let a = (36.0 * i as f32 - 90.0).to_radians();
                    at(r * a.cos(), r * a.sin() + 0.5)
                };
                painter.add(Shape::closed_line((0..10).map(point).collect(), stroke));
            }
            Icon::Overlay => {
                painter.rect_stroke(frame, 1.0, stroke, StrokeKind::Middle);
                painter.circle_stroke(at(-1.5, 0.0), 3.2, stroke);
                open(vec![at(2.0, 2.5), at(5.0, 4.5)]);
            }
            Icon::Smooth => {
                // Steps, and the curve through them.
                open(vec![
                    at(-7.0, 5.5),
                    at(-3.0, 5.5),
                    at(-3.0, 0.5),
                    at(2.0, 0.5),
                    at(2.0, -4.5),
                    at(7.0, -4.5),
                ]);
                open(vec![at(-7.0, 2.5), at(7.0, -7.0)]);
            }
            Icon::Help => {
                let middle = Align2::CENTER_CENTER;
                painter.text(center, middle, "?", theme::font(15.0), color);
            }
            Icon::Print => {
                let sheet =
                    |top: f32, bottom: f32| Rect::from_min_max(at(-4.0, top), at(4.0, bottom));
                painter.rect_stroke(sheet(-7.0, -2.5), 0.0, stroke, StrokeKind::Middle);
                open(vec![
                    at(-4.0, 3.5),
                    at(-7.0, 3.5),
                    at(-7.0, -2.5),
                    at(7.0, -2.5),
                    at(7.0, 3.5),
                    at(4.0, 3.5),
                ]);
                painter.rect_stroke(sheet(1.0, 7.0), 0.0, stroke, StrokeKind::Middle);
            }
            Icon::Stop => {
                let square = Rect::from_center_size(center, vec2(10.0, 10.0));
                painter.rect_filled(square, 1.0, color);
            }
            Icon::Text => {
                painter.rect_stroke(frame, 1.0, stroke, StrokeKind::Middle);
                painter.hline(
                    (frame.left() + 3.0)..=(center.x + 1.0),
                    center.y - 2.5,
                    stroke,
                );
                painter.hline(
                    (frame.left() + 3.0)..=(center.x - 1.0),
                    center.y + 1.5,
                    stroke,
                );
            }
        }
    }
}
