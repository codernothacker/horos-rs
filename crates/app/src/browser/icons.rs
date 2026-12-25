//! Icons of the study list.

use crate::theme::{Symbol, icon_stroke};
use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, vec2};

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

/// Small, for the end of a cell.
pub struct Lock;

impl Symbol for Lock {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let body = Rect::from_center_size(center + vec2(0.0, 2.0), vec2(8.0, 6.0));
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

/// Small, two sheets as one: studies that were merged.
pub struct Merged;

impl Symbol for Merged {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let line = Stroke::new(1.2, color);
        for at in [vec2(-1.5, -1.5), vec2(1.5, 1.5)] {
            let sheet = Rect::from_center_size(center + at, vec2(6.0, 6.0));
            painter.rect_stroke(sheet, 1.0, line, StrokeKind::Middle);
        }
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

/// Points to the right, or down when what is below is shown.
pub struct Triangle(pub bool);

impl Symbol for Triangle {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let points = if self.0 {
            [(-4.0, -2.2), (4.0, -2.2), (0.0, 3.2)]
        } else {
            [(-2.2, -4.0), (3.2, 0.0), (-2.2, 4.0)]
        };
        let points = points.map(|(x, y)| center + vec2(x, y));
        painter.add(Shape::convex_polygon(points.to_vec(), color, Stroke::NONE));
    }
}

/// A box, with a tick in it or not.
pub struct Check(pub bool);

impl Symbol for Check {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let frame = Rect::from_center_size(center, vec2(11.0, 11.0));
        let line = Stroke::new(1.0, color.gamma_multiply(0.8));
        painter.rect_stroke(frame, 2.0, line, StrokeKind::Inside);
        if self.0 {
            let points = [(-3.0, 0.0), (-0.8, 2.4), (3.2, -2.6)];
            let points = points.map(|(x, y)| center + vec2(x, y));
            painter.add(Shape::line(points.to_vec(), Stroke::new(1.5, color)));
        }
    }
}

/// A study that was taken or has arrived a short time ago.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fresh {
    /// Taken in the last 10 minutes, in the last hour, in the last 4 hours, or in one day.
    Taken(u8),
    Arriving,
}

impl Fresh {
    /// Seconds since it was taken, and since it came into the library.
    pub fn of(taken: Option<i64>, arrived: i64) -> Option<Self> {
        // The clock of the machine may be a little ahead.
        let quarter = match taken.filter(|t| *t > -3600) {
            Some(..600) => Some(4),
            Some(..3600) => Some(3),
            Some(..14_400) => Some(2),
            Some(..86_400) => Some(1),
            _ => None,
        };
        let arriving = (0..60).contains(&arrived).then_some(Self::Arriving);
        quarter.map(Self::Taken).or(arriving)
    }

    pub fn words(&self) -> &'static str {
        match self {
            Self::Taken(4) => "Taken in the last 10 minutes",
            Self::Taken(3) => "Taken in the last hour",
            Self::Taken(2) => "Taken in the last 4 hours",
            Self::Taken(_) => "Taken in the last 24 hours",
            Self::Arriving => "Has just arrived",
        }
    }
}

impl Symbol for Fresh {
    /// A disc that gets emptier, or an arrow into the list.
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        match self {
            Self::Taken(quarters) => {
                let line = Stroke::new(1.2, color);
                painter.circle_stroke(center, 4.4, line);
                let steps = u32::from(*quarters) * 6;
                let mut points = vec![center];
                points.extend((0..=steps).map(|i| {
                    let turn = i as f32 / 24.0 * std::f32::consts::TAU;
                    center + 4.4 * vec2(turn.sin(), -turn.cos())
                }));
                // Of parts that are convex, as egui asks for.
                for part in points[1..].windows(2) {
                    let part = vec![center, part[0], part[1]];
                    painter.add(Shape::convex_polygon(part, color, Stroke::NONE));
                }
            }
            Self::Arriving => {
                let line = Stroke::new(1.5, color);
                let [top, tip] = [center - vec2(0.0, 4.5), center + vec2(0.0, 3.5)];
                painter.line_segment([top, tip], line);
                for x in [-3.0, 3.0] {
                    painter.line_segment([tip, tip + vec2(x, -3.0)], line);
                }
            }
        }
    }
}

/// Three disks on each other: the library on this computer.
pub struct Drive;

impl Symbol for Drive {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let line = icon_stroke(color);
        for y in [-4.0, 0.0, 4.0] {
            let disk = Rect::from_center_size(center + vec2(0.0, y), vec2(11.0, 3.2));
            painter.rect_stroke(disk, 1.4, line, StrokeKind::Middle);
        }
    }
}

/// A computer of the network.
pub struct Node;

impl Symbol for Node {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let line = icon_stroke(color);
        let screen = Rect::from_center_size(center - vec2(0.0, 1.5), vec2(11.0, 7.0));
        painter.rect_stroke(screen, 1.0, line, StrokeKind::Middle);
        painter.line_segment([center + vec2(0.0, 2.0), center + vec2(0.0, 4.5)], line);
        painter.line_segment([center + vec2(-3.0, 5.0), center + vec2(3.0, 5.0)], line);
    }
}

/// An album filled by hand, or one that finds its studies: then with a lens.
pub struct Album(pub bool);

impl Symbol for Album {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let line = icon_stroke(color);
        let sheet = Rect::from_center_size(center, vec2(11.0, 9.0));
        painter.rect_stroke(sheet, 1.0, line, StrokeKind::Middle);
        if self.0 {
            let lens = center + vec2(2.0, 1.0);
            painter.circle(lens, 3.0, crate::theme::WELL, line);
            painter.line_segment([lens + vec2(2.2, 2.2), lens + vec2(5.0, 5.0)], line);
        } else {
            for x in [-2.0, 2.0] {
                painter.line_segment([center + vec2(x, -4.5), center + vec2(x, 4.5)], line);
            }
        }
    }
}

/// A window with a part at its left.
pub struct Side;

impl Symbol for Side {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        let line = icon_stroke(color);
        let frame = Rect::from_center_size(center, vec2(14.0, 11.0));
        painter.rect_stroke(frame, 1.5, line, StrokeKind::Middle);
        let x = frame.left() + 5.0;
        painter.vline(x, frame.y_range(), line);
    }
}
