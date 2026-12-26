//! Icons of the viewer.

use super::mouse::MouseTool;
use crate::theme::{self, Symbol, icon_stroke};
use eframe::egui::{Align2, Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, vec2};
use viewer_mpr::View;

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
    Play,
    Stop,
    FullScreen,
    Overlay,
    Shutter,
    Smooth,
    Help,
    Print,
    Database,
    Series,
    Patient(bool),
    Mouse(MouseTool),
    Volume,
    Plane(View),
    Sync,
    Propagate,
    Link,
    Movie,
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
            // A box, and the side that is seen.
            Icon::Plane(view) => {
                let (left, right, back) = (-7.0, 3.0, 4.0);
                let front = vec![
                    at(left, -2.5),
                    at(right, -2.5),
                    at(right, 7.0),
                    at(left, 7.0),
                ];
                let top = vec![
                    at(left, -2.5),
                    at(left + back, -6.5),
                    at(right + back, -6.5),
                    at(right, -2.5),
                ];
                let side = vec![
                    at(right, -2.5),
                    at(right + back, -6.5),
                    at(right + back, 3.0),
                    at(right, 7.0),
                ];
                for face in [&front, &top, &side] {
                    painter.add(Shape::closed_line(face.clone(), stroke));
                }
                filled(match view {
                    View::Axial => top,
                    View::Coronal => front,
                    View::Sagittal => side,
                });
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
            Icon::Overlay => {
                painter.rect_stroke(frame, 1.0, stroke, StrokeKind::Middle);
                painter.circle_stroke(at(-1.5, 0.0), 3.2, stroke);
                open(vec![at(2.0, 2.5), at(5.0, 4.5)]);
            }
            Icon::Shutter => {
                painter.rect_filled(frame, 1.0, color);
                let free = Rect::from_center_size(center, frame.size() * vec2(0.5, 0.45));
                painter.rect_filled(free, 1.0, theme::IMAGE);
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
            Icon::Database => {
                // A drawer of studies: three discs above each other.
                let half = |y: f32, from: i32, to: i32| {
                    let point = |i: i32| {
                        let a = (15.0 * i as f32).to_radians();
                        at(6.5 * a.cos(), y + 2.2 * a.sin())
                    };
                    open((from..=to).map(point).collect());
                };
                half(-5.0, 0, 24);
                for y in [-1.3, 2.4, 6.0] {
                    half(y, 0, 12);
                }
                for x in [-6.5, 6.5] {
                    open(vec![at(x, -5.0), at(x, 6.0)]);
                }
            }
            Icon::Series => {
                for (x, y) in [(-2.5, -2.5), (0.0, 0.0)] {
                    let sheet = Rect::from_center_size(at(x + 1.2, y + 1.2), vec2(11.0, 9.5));
                    painter.rect_filled(sheet, 1.0, theme::PANEL);
                    painter.rect_stroke(sheet, 1.0, stroke, StrokeKind::Middle);
                }
                painter.circle_filled(at(1.2, 1.2), 2.4, color);
            }
            Icon::Patient(next) => {
                let side = if next { 1.0 } else { -1.0 };
                let x = -2.5 * side;
                painter.circle_filled(at(x, -4.0), 2.8, color);
                let body = [
                    (-4.5, 6.0),
                    (-4.0, 2.0),
                    (-2.0, 0.2),
                    (2.0, 0.2),
                    (4.0, 2.0),
                ];
                let mut body: Vec<Pos2> = body.iter().map(|(a, b)| at(x + a, *b)).collect();
                body.push(at(x + 4.5, 6.0));
                filled(body);
                filled(vec![
                    at(4.0 * side, -3.0),
                    at(8.0 * side, 0.0),
                    at(4.0 * side, 3.0),
                ]);
            }
            Icon::Mouse(tool) => self.mouse(tool, painter, center, color),
            Icon::Volume => {
                let (top, front, side) = (
                    [at(0.0, -7.5), at(6.5, -4.0), at(0.0, -0.5), at(-6.5, -4.0)],
                    [at(-6.5, -4.0), at(0.0, -0.5), at(0.0, 7.5), at(-6.5, 4.0)],
                    [at(6.5, -4.0), at(0.0, -0.5), at(0.0, 7.5), at(6.5, 4.0)],
                );
                for (face, light) in [(top, 0.75), (front, 0.45), (side, 0.2)] {
                    let fill = color.gamma_multiply(light);
                    painter.add(Shape::convex_polygon(face.to_vec(), fill, Stroke::NONE));
                }
                for face in [top, front, side] {
                    painter.add(Shape::closed_line(face.to_vec(), Stroke::new(0.8, color)));
                }
            }
            Icon::Sync => {
                // Two series, and a slice at the same height in both.
                for x in [-4.6, 4.6] {
                    let sheet = Rect::from_center_size(at(x, 0.0), vec2(6.0, 12.5));
                    painter.rect_stroke(sheet, 1.0, stroke, StrokeKind::Middle);
                }
                let line = Stroke::new(1.8, theme::ACCENT.gamma_multiply(color_part(color)));
                painter.line_segment([at(-8.0, 1.5), at(8.0, 1.5)], line);
            }
            Icon::Propagate => {
                let sheet = |x: f32, y: f32| Rect::from_center_size(at(x, y), vec2(5.5, 5.0));
                painter.rect_filled(sheet(-5.0, 0.0), 0.5, color);
                for y in [-5.0, 5.0] {
                    painter.rect_stroke(sheet(5.0, y), 0.5, stroke, StrokeKind::Middle);
                    open(vec![at(-2.0, 0.2 * y), at(1.2, 0.8 * y)]);
                }
            }
            Icon::Link => {
                for s in [-1.0, 1.0] {
                    let ring = Rect::from_center_size(at(3.4 * s, 0.0), vec2(8.0, 6.0));
                    painter.rect_stroke(ring, 3.0, stroke, StrokeKind::Middle);
                }
                open(vec![at(-2.6, 0.0), at(2.6, 0.0)]);
            }
            Icon::Movie => {
                // A strip of film with holes at both edges.
                painter.rect_stroke(frame, 1.0, stroke, StrokeKind::Middle);
                for x in [-4.0, 4.0] {
                    painter.vline(center.x + x, frame.y_range(), stroke);
                    for y in [-4.0, 0.0, 4.0] {
                        let hole = center + vec2(x + 1.8 * x.signum(), y);
                        painter.circle_filled(hole, 0.9, color);
                    }
                }
                filled(vec![at(-1.5, -2.5), at(2.2, 0.0), at(-1.5, 2.5)]);
            }
            Icon::Stop => {
                let square = Rect::from_center_size(center, vec2(10.0, 10.0));
                painter.rect_filled(square, 1.0, color);
            }
        }
    }
}

/// How much of a colour is left when the tool cannot be used.
fn color_part(color: Color32) -> f32 {
    f32::from(color.a()) / 255.0
}

impl Icon {
    fn mouse(self, tool: MouseTool, painter: &Painter, center: Pos2, color: Color32) {
        let stroke = icon_stroke(color);
        let at = |x: f32, y: f32| center + vec2(x, y);
        let head = |tip: Pos2, to: eframe::egui::Vec2| {
            let side = vec2(-to.y, to.x) * 0.55;
            let points = vec![tip, tip - to + side, tip - to - side];
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
        };
        match tool {
            MouseTool::Window => {
                // The sun of the brightness, half of it dark.
                for i in 0..8 {
                    let a = (45.0 * i as f32).to_radians();
                    let to = vec2(a.cos(), a.sin());
                    painter.line_segment([center + to * 5.8, center + to * 8.0], stroke);
                }
                painter.circle_stroke(center, 4.0, stroke);
                let half = |i: i32| {
                    let a = (-90.0 + 15.0 * i as f32).to_radians();
                    at(4.0 * a.cos(), 4.0 * a.sin())
                };
                let half = (0..=12).map(half).collect();
                painter.add(Shape::convex_polygon(half, color, Stroke::NONE));
            }
            MouseTool::Move => {
                painter.line_segment([at(-6.0, 0.0), at(6.0, 0.0)], stroke);
                painter.line_segment([at(0.0, -6.0), at(0.0, 6.0)], stroke);
                for (x, y) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                    head(at(8.0 * x, 8.0 * y), vec2(x, y) * 3.5);
                }
            }
            MouseTool::Zoom => {
                painter.circle_stroke(at(-1.5, -1.5), 5.0, stroke);
                painter.line_segment([at(2.2, 2.2), at(7.0, 7.0)], Stroke::new(2.4, color));
                painter.line_segment([at(-4.0, -1.5), at(1.0, -1.5)], stroke);
                painter.line_segment([at(-1.5, -4.0), at(-1.5, 1.0)], stroke);
            }
            MouseTool::Rotate => {
                let arc = |from: f32| {
                    let point = |i: i32| {
                        let a = (from + 13.0 * i as f32).to_radians();
                        at(6.0 * a.cos(), 6.0 * a.sin())
                    };
                    painter.add(Shape::line((0..=10).map(point).collect(), stroke));
                };
                arc(-160.0);
                arc(20.0);
                head(at(6.8, 1.6), vec2(0.7, 3.4));
                head(at(-6.8, -1.6), vec2(-0.7, -3.4));
            }
            MouseTool::Scroll => {
                for i in [-1.0, 0.0, 1.0] {
                    let middle = at(-2.0, 4.5 * i);
                    let sheet = [
                        middle + vec2(-6.0, 0.0),
                        middle + vec2(-1.0, -2.4),
                        middle + vec2(4.5, 0.0),
                        middle + vec2(-0.5, 2.4),
                    ];
                    painter.add(Shape::convex_polygon(
                        sheet.to_vec(),
                        if i == 0.0 {
                            color
                        } else {
                            Color32::TRANSPARENT
                        },
                        Stroke::new(1.0, color),
                    ));
                }
                painter.line_segment([at(6.5, -4.0), at(6.5, 4.0)], stroke);
                head(at(6.5, 7.5), vec2(0.0, 3.4));
                head(at(6.5, -7.5), vec2(0.0, -3.4));
            }
        }
    }
}
