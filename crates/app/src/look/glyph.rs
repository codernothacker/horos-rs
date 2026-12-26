//! Pictures for controls, drawn for this program: lines in a field of 20 x 20.

use crate::theme::Symbol;
use eframe::egui::epaint::PathStroke;
use eframe::egui::{Color32, Painter, Pos2, Shape, Stroke, Vec2, vec2};
use std::sync::OnceLock;

// Some have no control yet.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glyph {
    Back,
    Library,
    Find,
    Import,
    Send,
    Network,
    Contrast,
    Move,
    Zoom,
    Scroll,
    Length,
    Oval,
    Angle,
    Arrow,
    Cube,
    Layout,
    Link,
    Play,
    Mark,
    Report,
    More,
    Star,
    Clock,
    Stop,
    Close,
    Turn,
    Slab,
    Layers,
    Reset,
    Fit,
    Print,
    Window,
    Full,
    Eye,
    Help,
    Down,
    Check,
    Brush,
    Pointer,
    Text,
    Pencil,
    Box,
    Polygon,
    Point,
    Sort,
    Bin,
    Film,
    Plus,
    Next,
    Glasses,
    Fusion,
    Axis,
    Perpendicular,
    Push,
}

const PATHS: [&str; 54] = [
    // Back
    "M12 4l-6 6 6 6",
    // Library
    "M4 5v10c0 1.4 2.7 2.5 6 2.5s6-1.1 6-2.5V5M4 5c0 1.4 2.7 2.5 6 2.5S16 6.4 16 5 13.3 2.5 10 2.5 4 3.6 4 5zM4 10c0 1.4 2.7 2.5 6 2.5s6-1.1 6-2.5",
    // Find
    "M9 3.5a5.5 5.5 0 100 11 5.5 5.5 0 000-11zM13 13l4 4",
    // Import
    "M10 3v9M6.5 8.5L10 12l3.5-3.5M3.5 13v3.5h13V13",
    // Send
    "M3 10l14-6-5 13-3-5.5z",
    // Network
    "M10 2.8a7.2 7.2 0 100 14.4 7.2 7.2 0 000-14.4zM2.8 10h14.4M10 2.8c4 4 4 10.4 0 14.4M10 2.8c-4 4-4 10.4 0 14.4",
    // Contrast
    "M10 3a7 7 0 100 14 7 7 0 000-14zM10 3v14M12 6h2.7M12 9h4.5M12 12h4.2M12 15h2",
    // Move
    "M10 2.5v15M2.5 10h15M7.8 4.7L10 2.5l2.2 2.2M7.8 15.3L10 17.5l2.2-2.2M4.7 7.8L2.5 10l2.2 2.2M15.3 7.8l2.2 2.2-2.2 2.2",
    // Zoom
    "M9 3.5a5.5 5.5 0 100 11 5.5 5.5 0 000-11zM13 13l4 4M9 6.5v5M6.5 9h5",
    // Scroll
    "M4 7l6-3 6 3-6 3zM4 10.5l6 3 6-3M4 14l6 3 6-3",
    // Length
    "M3 13L13 3l4 4L7 17zM6.5 9.5l1.7 1.7M9 7l1.7 1.7M11.5 4.5l1.7 1.7",
    // Oval
    "M10 4.5c4 0 7 2.2 7 5.5s-3 5.5-7 5.5S3 13.3 3 10s3-5.5 7-5.5z",
    // Angle
    "M16.5 16H3.5L13 4M9.5 16c0-1.6-.6-2.9-1.6-4",
    // Arrow
    "M4 16L16 4M9.5 4H16v6.5",
    // Cube
    "M10 2.5l6.5 3.7v7.6L10 17.5l-6.5-3.7V6.2zM3.5 6.2L10 10l6.5-3.8M10 10v7.5",
    // Layout
    "M3 4h14v12H3zM10 4v12",
    // Link
    "M8 12l4-4M7 9.5L5 11.5a2.5 2.5 0 003.5 3.5l2-2M13 10.5l2-2A2.5 2.5 0 0011.5 5l-2 2",
    // Play
    "M6 4l10 6-10 6z",
    // Mark
    "M5 3h10v14l-5-3.5L5 17z",
    // Report
    "M5 2.5h7l3.5 3.5v11.5H5zM7.5 9h5M7.5 12h5",
    // More
    "M4.5 10h.1M10 10h.1M15.5 10h.1",
    // Star
    "M10 3l2.1 4.5 4.9.6-3.6 3.4.9 4.9L10 14l-4.3 2.4.9-4.9L3 8.1l4.9-.6z",
    // Clock
    "M10 3a7 7 0 100 14 7 7 0 000-14zM10 6v4l3 2",
    // Stop
    "M6 5h8v10H6z",
    // Close
    "M5.5 5.5l9 9M14.5 5.5l-9 9",
    // Turn
    "M15.8 7.2A6.5 6.5 0 1016.5 10M16.3 3.5v3.9h-3.9",
    // Slab
    "M3.5 6h13M3.5 10h13M3.5 14h13M10 2.5v15",
    // Layers
    "M3 7h9v9H3zM8 4h9v9h-3",
    // Reset
    "M4.2 7.2A6.5 6.5 0 113.5 10M3.7 3.5v3.9h3.9",
    // Fit
    "M3.5 7V3.5H7M13 3.5h3.5V7M16.5 13v3.5H13M7 16.5H3.5V13",
    // Print
    "M6 8V3h8v5M6 14H3.5V8h13v6H14M6 12h8v5H6z",
    // Window
    "M3 4.5h14v11H3zM3 8h14",
    // Full
    "M12 3.5h4.5V8M8 16.5H3.5V12M16.5 3.5L11.5 8.5M3.5 16.5l5-5",
    // Eye
    "M2.5 10c2-3.7 4.5-5.5 7.5-5.5s5.5 1.8 7.5 5.5c-2 3.7-4.5 5.5-7.5 5.5S4.5 13.7 2.5 10zM10 7.7a2.3 2.3 0 100 4.6 2.3 2.3 0 000-4.6z",
    // Help
    "M7.5 7.5a2.5 2.5 0 113.6 2.2c-.8.4-1.1.9-1.1 1.8M10 14.5h.1",
    // Down
    "M5.5 8l4.5 4.5L14.5 8",
    // Check
    "M4.5 10.5l3.5 3.5 7.5-8",
    // Brush
    "M16.5 3.5L9 11M9 11c-2.3-.6-4 .7-4 2.7 0 1.3-.8 2-1.8 2.3 3.3 1 7.3.3 7.3-3 0-1-.6-1.7-1.5-2z",
    // Pointer
    "M5 3l10.5 7.3-4.8.7 2.7 4.8-2 1.1-2.7-4.8L5 15.5z",
    // Text
    "M4.5 6V4h11v2M10 4v12M8 16h4",
    // Pencil
    "M4 16l.8-3.5L13.5 3.8l2.7 2.7L7.5 15.2z",
    // Box
    "M3.5 5h13v10h-13z",
    // Polygon
    "M10 3l7 5.2L14.3 16H5.7L3 8.2z",
    // Point
    "M10 8.5a1.5 1.5 0 100 3 1.5 1.5 0 000-3zM10 2.5V6M10 14v3.5M2.5 10H6M14 10h3.5",
    // Sort
    "M6 4v12M3.5 13.5L6 16l2.5-2.5M14 16V4M11.5 6.5L14 4l2.5 2.5",
    // Bin
    "M4 5.5h12M8 5.5V3.5h4v2M5.5 5.5l.7 11h7.6l.7-11M8.5 8.5v5M11.5 8.5v5",
    // Film
    "M3 4.5h14v11H3zM6.5 4.5v11M13.5 4.5v11M3 8.2h3.5M3 11.8h3.5M13.5 8.2H17M13.5 11.8H17",
    // Plus
    "M10 4v12M4 10h12",
    // Next
    "M8 4l6 6-6 6",
    // Glasses
    "M5.8 7a3.2 3.2 0 100 6.4 3.2 3.2 0 000-6.4zM14.2 7a3.2 3.2 0 100 6.4 3.2 3.2 0 000-6.4zM8.8 9.4h2.4",
    // Fusion
    "M7.5 5a5 5 0 100 10 5 5 0 000-10zM12.5 5a5 5 0 100 10 5 5 0 000-10z",
    // Axis
    "M6.5 4h7l.5 12H6zM10 2v16M2.5 10h15",
    // Perpendicular
    "M2.5 4.5h15M6.5 4.5V17M13.5 4.5v8.5",
    // Push
    "M7 6.5a3.5 3.5 0 100 7 3.5 3.5 0 000-7zM11 2.5c.3 3.4 4.5 4 4.5 7.5s-4.2 4.1-4.5 7.5",
];

/// The lines of one picture, around its middle.
type Lines = Vec<Vec<Vec2>>;

impl Glyph {
    fn lines(self) -> &'static Lines {
        static ALL: OnceLock<Vec<Lines>> = OnceLock::new();
        &ALL.get_or_init(|| PATHS.iter().map(|p| lines(p)).collect())[self as usize]
    }

    /// `size` is the side of its field.
    pub fn paint(self, painter: &Painter, center: Pos2, size: f32, color: Color32) {
        let scale = size / 20.0;
        let width = (1.5 * scale).max(1.3);
        for line in self.lines() {
            let points: Vec<Pos2> = line.iter().map(|p| center + *p * scale).collect();
            if let [a, b] = points[..] {
                if (b - a).length() < width {
                    painter.circle_filled(a, width, color);
                } else {
                    painter.line_segment([a, b], Stroke::new(width, color));
                }
                continue;
            }
            let closed = points.first() == points.last();
            let stroke = PathStroke::new(width, color);
            painter.add(if closed {
                Shape::closed_line(points[1..].to_vec(), stroke)
            } else {
                Shape::line(points, stroke)
            });
        }
    }
}

impl Symbol for Glyph {
    fn draw(&self, painter: &Painter, center: Pos2, color: Color32) {
        self.paint(painter, center, 18.0, color);
    }
}

/// Reads the commands M, L, H, V, C, S, A and Z of SVG, also relative ones.
fn lines(path: &str) -> Lines {
    let mut all: Lines = Vec::new();
    let mut now: Vec<Vec2> = Vec::new();
    let (mut at, mut start, mut control) = (Vec2::ZERO, Vec2::ZERO, Vec2::ZERO);
    let mut rest = path;
    let mut command = 'M';
    loop {
        rest = rest.trim_start_matches([' ', ',']);
        let Some(next) = rest.chars().next() else {
            break;
        };
        if next.is_ascii_alphabetic() {
            command = next;
            rest = &rest[1..];
        }
        let from = if command.is_ascii_lowercase() {
            at
        } else {
            Vec2::ZERO
        };
        let mut last_control = None;
        match command.to_ascii_uppercase() {
            'M' => {
                if now.len() > 1 {
                    all.push(std::mem::take(&mut now));
                }
                at = from + pair(&mut rest);
                start = at;
                now = vec![at];
                // More pairs after it are lines.
                command = if command == 'm' { 'l' } else { 'L' };
            }
            'L' => {
                at = from + pair(&mut rest);
                now.push(at);
            }
            'H' => {
                at.x = from.x + number(&mut rest);
                now.push(at);
            }
            'V' => {
                at.y = from.y + number(&mut rest);
                now.push(at);
            }
            kind @ ('C' | 'S') => {
                let first = if kind == 'C' {
                    from + pair(&mut rest)
                } else {
                    at * 2.0 - control
                };
                let second = from + pair(&mut rest);
                let end = from + pair(&mut rest);
                for i in 1..=10_u8 {
                    let t = f32::from(i) / 10.0;
                    let u = 1.0 - t;
                    let point = at * (u * u * u)
                        + first * (3.0 * u * u * t)
                        + second * (3.0 * u * t * t)
                        + end * (t * t * t);
                    now.push(point);
                }
                at = end;
                last_control = Some(second);
            }
            'A' => {
                let radius = pair(&mut rest);
                number(&mut rest);
                let (large, sweep) = (flag(&mut rest), flag(&mut rest));
                let end = from + pair(&mut rest);
                arc(&mut now, at, end, radius.x, large, sweep);
                at = end;
            }
            _ => {
                now.push(start);
                at = start;
            }
        }
        control = last_control.unwrap_or(at);
    }
    if now.len() > 1 {
        all.push(now);
    }
    let middle = vec2(10.0, 10.0);
    all.iter_mut().flatten().for_each(|p| *p -= middle);
    all
}

/// Of a circle, not of an ellipse.
fn arc(line: &mut Vec<Vec2>, from: Vec2, to: Vec2, radius: f32, large: bool, sweep: bool) {
    let half = (to - from) / 2.0;
    let radius = radius.max(half.length());
    let away = (radius * radius - half.length_sq()).max(0.0).sqrt();
    let side = if large == sweep { -1.0 } else { 1.0 };
    let center = from + half + half.normalized().rot90() * -(away * side);
    let start = (from - center).angle();
    let mut turn = (to - center).angle() - start;
    if sweep && turn < 0.0 {
        turn += std::f32::consts::TAU;
    } else if !sweep && turn > 0.0 {
        turn -= std::f32::consts::TAU;
    }
    let steps = (turn.abs() / 0.25).ceil().max(2.0) as u16;
    for i in 1..=steps {
        let angle = start + turn * f32::from(i) / f32::from(steps);
        line.push(center + Vec2::angled(angle) * radius);
    }
}

fn pair(rest: &mut &str) -> Vec2 {
    vec2(number(rest), number(rest))
}

/// The two flags of an arc can stand without a space.
fn flag(rest: &mut &str) -> bool {
    *rest = rest.trim_start_matches([' ', ',']);
    let on = rest.starts_with('1');
    *rest = rest.get(1..).unwrap_or_default();
    on
}

fn number(rest: &mut &str) -> f32 {
    *rest = rest.trim_start_matches([' ', ',']);
    let mut dot = false;
    let end = rest.char_indices().find(|(i, c)| match c {
        '-' => *i > 0,
        '.' => std::mem::replace(&mut dot, true),
        c => !c.is_ascii_digit(),
    });
    let (value, after) = rest.split_at(end.map_or(rest.len(), |e| e.0));
    *rest = after;
    value.parse().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_picture_is_in_its_field() {
        for path in PATHS {
            let lines = lines(path);
            assert!(!lines.is_empty(), "{path}");
            for p in lines.iter().flatten() {
                assert!(p.x.abs() <= 9.0 && p.y.abs() <= 9.0, "{path}: {p}");
            }
        }
        assert_eq!(Glyph::Push as usize + 1, PATHS.len());
    }

    #[test]
    fn a_circle_of_two_arcs_is_round() {
        let circle = lines("M10 3a7 7 0 100 14 7 7 0 000-14z");
        assert!(circle[0].iter().all(|p| (p.length() - 7.0).abs() < 0.01));
        assert!(circle[0].iter().any(|p| p.x > 6.9) && circle[0].iter().any(|p| p.x < -6.9));
    }
}
