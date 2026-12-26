//! The large icons of the toolbar. All are drawn new.

use crate::theme::{self, Symbol};
use crate::viewer::marked::Marked;
use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2, vec2};

#[derive(Clone, Copy, Debug)]
pub enum Icon {
    Import,
    Export,
    Query,
    Send,
    Anonymize,
    Burn,
    Delete,
    Viewers,
    Viewer,
    Marked(Marked),
    Report,
    Sources,
    MetaData,
    Movie,
    Mail,
    More,
}

/// Lines and areas around a middle.
struct Pen<'a> {
    painter: &'a Painter,
    center: Pos2,
    color: Color32,
}

impl Pen<'_> {
    fn stroke(&self) -> Stroke {
        Stroke::new(1.8, self.color)
    }

    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.center + vec2(x, y)
    }

    fn path(&self, points: &[(f32, f32)], closed: bool) {
        let points = points.iter().map(|p| self.at(p.0, p.1)).collect();
        self.painter.add(if closed {
            Shape::closed_line(points, self.stroke())
        } else {
            Shape::line(points, self.stroke())
        });
    }

    fn frame(&self, x: f32, y: f32, size: Vec2, radius: f32) -> Rect {
        let rect = Rect::from_center_size(self.at(x, y), size);
        let painter = self.painter;
        painter.rect_stroke(rect, radius, self.stroke(), StrokeKind::Middle);
        rect
    }

    /// A thick arrow from one place to another.
    fn arrow(&self, from: (f32, f32), to: (f32, f32)) {
        let color = self.color;
        let (from, to) = (self.at(from.0, from.1), self.at(to.0, to.1));
        let along = (to - from).normalized();
        let across = along.rot90();
        let neck = to - along * 7.0;
        let line = Stroke::new(3.6, color);
        self.painter.line_segment([from, neck + along], line);
        let head = vec![to, neck + across * 6.0, neck - across * 6.0];
        let head = Shape::convex_polygon(head, color, Stroke::NONE);
        self.painter.add(head);
    }

    fn folder(&self) {
        let outline = [
            (-13.0, -8.0),
            (-4.0, -8.0),
            (-1.0, -4.5),
            (13.0, -4.5),
            (13.0, 12.0),
            (-13.0, 12.0),
        ];
        self.path(&outline, true);
    }

    fn disc(&self, x: f32, y: f32, radius: f32) {
        let center = self.at(x, y);
        self.painter.circle_stroke(center, radius, self.stroke());
        self.painter
            .circle_stroke(center, radius * 0.27, self.stroke());
    }

    /// A slice through a body.
    fn slice(&self, rect: Rect) {
        let size = rect.size() * vec2(0.66, 0.54);
        let color = self.color;
        let middle = rect.center();
        let painter = self.painter;
        painter.rect_filled(Rect::from_center_size(middle, size), size.y / 2.0, color);
        let hole = color.gamma_multiply(0.35);
        for x in [-0.22, 0.22] {
            let lung = middle + vec2(size.x * x, 0.0);
            painter.circle_filled(lung, size.y * 0.24, hole);
        }
    }
}

impl Symbol for Icon {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let p = Pen {
            painter,
            center,
            color,
        };
        match self {
            Self::Import => {
                p.folder();
                p.arrow((0.0, -14.0), (0.0, 7.0));
            }
            Self::Export => {
                p.folder();
                p.arrow((0.0, 7.0), (0.0, -15.0));
            }
            Self::Query => {
                p.frame(-3.0, -3.0, vec2(21.0, 15.0), 1.5);
                p.path(&[(-3.0, 5.0), (-3.0, 10.0)], false);
                p.path(&[(-9.0, 11.0), (3.0, 11.0)], false);
                let lens = p.at(7.0, 5.0);
                let accent = Stroke::new(2.2, p.color);
                painter.circle(lens, 6.0, theme::PANEL, accent);
                painter.line_segment([p.at(11.5, 9.5), p.at(15.0, 13.5)], accent);
            }
            Self::Send => {
                p.frame(-6.0, 0.0, vec2(16.0, 20.0), 1.5);
                p.path(&[(-10.0, -5.0), (-3.0, -5.0)], false);
                p.path(&[(-10.0, -1.0), (-5.0, -1.0)], false);
                p.arrow((-3.0, 4.0), (15.0, 4.0));
            }
            Self::Anonymize => {
                p.painter.circle_stroke(p.at(0.0, -5.5), 6.0, p.stroke());
                p.path(
                    &[
                        (-12.0, 13.0),
                        (-10.0, 6.0),
                        (-5.0, 3.0),
                        (5.0, 3.0),
                        (10.0, 6.0),
                        (12.0, 13.0),
                    ],
                    true,
                );
                let bar = Rect::from_center_size(p.at(0.0, -6.0), vec2(20.0, 5.0));
                painter.rect_filled(bar, 0.5, p.color);
            }
            Self::Burn => {
                p.disc(0.0, -2.0, 12.0);
                p.arrow((9.0, 1.0), (9.0, 15.0));
            }
            Self::Delete => {
                let red = Pen {
                    color: p.color,
                    ..p
                };
                let body = [(-8.0, -7.0), (-6.5, 13.0), (6.5, 13.0), (8.0, -7.0)];
                red.path(&body, false);
                red.path(&[(-11.0, -7.0), (11.0, -7.0)], false);
                red.path(
                    &[(-4.0, -7.0), (-4.0, -11.0), (4.0, -11.0), (4.0, -7.0)],
                    false,
                );
                for x in [-3.0, 0.0, 3.0] {
                    red.path(&[(x, -2.5), (x, 9.0)], false);
                }
            }
            Self::Viewers => {
                p.path(&[(-13.0, 5.0), (-13.0, -12.0), (8.0, -12.0)], false);
                let front = p.frame(2.0, 2.0, vec2(23.0, 20.0), 1.0);
                painter.rect_filled(front.shrink(1.5), 0.0, theme::IMAGE);
                p.slice(front);
            }
            Self::Viewer => {
                let screen = p.frame(0.0, 0.0, vec2(27.0, 24.0), 1.0);
                painter.rect_filled(screen.shrink(1.5), 0.0, theme::IMAGE);
                p.slice(screen);
            }
            Self::Marked(marked) => {
                let screen = p.frame(0.0, 0.0, vec2(27.0, 24.0), 1.0);
                painter.rect_filled(screen.shrink(1.5), 0.0, theme::IMAGE);
                if *marked != Marked::Rois {
                    // A star, as key images have it.
                    let (x, y) = if *marked == Marked::Both {
                        (-5.5, -4.0)
                    } else {
                        (0.0, 0.5)
                    };
                    let size = if *marked == Marked::Both { 6.5 } else { 9.0 };
                    let color = p.color;
                    let middle = p.at(x, y);
                    let tip = |i: usize, r: f32| {
                        let turn = i as f32 * std::f32::consts::PI / 5.0;
                        middle + vec2(turn.sin(), -turn.cos()) * r
                    };
                    for i in 0..5 {
                        let (left, right) = ((2 * i + 9) % 10, 2 * i + 1);
                        let points = vec![
                            tip(2 * i, size),
                            tip(right, size * 0.42),
                            middle,
                            tip(left, size * 0.42),
                        ];
                        painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
                    }
                }
                if *marked != Marked::Keys {
                    let (x, y) = if *marked == Marked::Both {
                        (5.0, 4.0)
                    } else {
                        (0.0, 0.0)
                    };
                    let size = if *marked == Marked::Both { 9.0 } else { 14.0 };
                    let line = Stroke::new(1.8, p.color);
                    let around = Rect::from_center_size(p.at(x, y), vec2(size, size));
                    painter.circle_stroke(around.center(), size / 2.0, line);
                    for corner in [around.left_top(), around.right_bottom()] {
                        let handle = Rect::from_center_size(corner, vec2(3.0, 3.0));
                        painter.rect_filled(handle, 0.0, line.color);
                    }
                }
            }
            Self::Report => {
                p.path(
                    &[
                        (-9.0, -13.0),
                        (4.0, -13.0),
                        (9.0, -8.0),
                        (9.0, 13.0),
                        (-9.0, 13.0),
                    ],
                    true,
                );
                for (y, end) in [(-5.0, 5.0), (-1.0, 5.0), (3.0, 5.0), (7.0, 0.0)] {
                    p.path(&[(-5.0, y), (end, y)], false);
                }
            }
            Self::Sources => {
                let window = p.frame(0.0, 0.0, vec2(27.0, 22.0), 2.0);
                let side = window.with_max_x(window.left() + 9.0);
                painter.rect_filled(side.shrink(1.5), 0.0, p.color);
                p.path(&[(-4.5, -11.0), (-4.5, 11.0)], false);
            }
            Self::MetaData => {
                p.frame(0.0, 0.0, vec2(25.0, 24.0), 1.5);
                for y in [-6.0, 0.0, 6.0] {
                    painter.circle_filled(p.at(-7.0, y), 1.6, color);
                    p.path(&[(-3.0, y), (8.0, y)], false);
                }
            }
            Self::Movie => {
                p.frame(0.0, 0.0, vec2(27.0, 20.0), 1.5);
                for x in [-9.0, -3.0, 3.0, 9.0] {
                    for y in [-6.5, 6.5] {
                        painter.circle_filled(p.at(x, y), 1.4, color);
                    }
                }
                let play = vec![p.at(-3.0, -4.0), p.at(4.5, 0.0), p.at(-3.0, 4.0)];
                painter.add(Shape::convex_polygon(play, color, Stroke::NONE));
            }
            Self::Mail => {
                p.frame(0.0, 0.0, vec2(27.0, 19.0), 1.5);
                p.path(&[(-13.0, -8.5), (0.0, 2.0), (13.0, -8.5)], false);
            }
            Self::More => {
                for x in [-8.0, 0.0, 8.0] {
                    painter.circle_filled(p.at(x, 0.0), 2.4, color);
                }
            }
        }
    }

    fn extent(&self) -> f32 {
        32.0
    }
}
