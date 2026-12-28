//! The look of the program: colours, type and shapes, as in the design. Images fill the window
//! and controls float above them. The widgets are in [`widgets`], the pictures on them in
//! [`glyph`], and what finds every function by its name in [`search`].

mod day;
mod font;
pub mod glyph;
pub mod search;
#[cfg(test)]
mod tests;
pub mod widgets;

pub use day::{apart, day, day_title};
pub use font::{Weight, fonts, more_letters, text};
pub use glyph::Glyph;

use eframe::egui::{self, Color32, Context, CornerRadius, Id, Painter, Rect, Shape, Stroke};
use eframe::egui::{StrokeKind, epaint::Shadow};

// Colours

/// The newest study, or that of today.
pub const NOW: Color32 = Color32::from_rgb(0xff, 0x84, 0x63);
/// The study that it is compared with.
pub const BEFORE: Color32 = Color32::from_rgb(0x57, 0xd6, 0xdc);
/// One for each study in sight, the newest first. The date always stands beside it.
pub const STUDIES: [Color32; 6] = [
    NOW,
    BEFORE,
    Color32::from_rgb(0xc3, 0xa6, 0xff),
    Color32::from_rgb(0xa9, 0xdc, 0x76),
    Color32::from_rgb(0xff, 0xd1, 0x66),
    Color32::from_rgb(0xff, 0x9b, 0xd2),
];
/// Studies that are not in sight.
pub const REST: Color32 = Color32::from_rgb(0x8d, 0x95, 0xa3);
pub const INK: Color32 = Color32::from_rgb(0xf5, 0xf7, 0xfa);
pub const DIM: Color32 = Color32::from_rgb(0xb4, 0xbc, 0xc8);
pub const WARN: Color32 = Color32::from_rgb(0xff, 0xc4, 0x6b);
/// Behind lists, in the start screen and in dialogs.
pub const GROUND: Color32 = Color32::from_rgb(0x0b, 0x0d, 0x13);
/// Text on [`INK`] and white.
pub const ON_LIGHT: Color32 = Color32::from_rgb(0x0c, 0x0f, 0x14);

/// Under floating controls. So dense that text on it can be read above white bone, too.
pub fn glass() -> Color32 {
    Color32::from_rgba_unmultiplied(0x1c, 0x20, 0x29, 0xe6)
}

/// The chosen one of several, on glass.
pub fn chosen() -> Color32 {
    Color32::from_white_alpha(0x2e)
}

pub fn hovered() -> Color32 {
    Color32::from_white_alpha(0x18)
}

/// The colour of a study by its place among those in sight, the newest first.
pub fn of_study(place: usize) -> Color32 {
    STUDIES[place % STUDIES.len()]
}

// Type, in points

pub const NAME: f32 = 92.0;
pub const TITLE: f32 = 25.0;
pub const LARGE: f32 = 16.0;
pub const BODY: f32 = 15.0;
pub const NOTE: f32 = 14.0;
pub const SMALL: f32 = 13.0;

// Shapes, in points

/// Between the edge of the window and what floats.
pub const EDGE: f32 = 24.0;
/// Between things that float.
pub const GAP: f32 = 10.0;

/// The height of controls. In a small window they are smaller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Usual,
    Small,
}

impl Size {
    /// For a window of this width and height.
    pub fn of(window: egui::Vec2) -> Self {
        if window.x < 1300.0 || window.y < 760.0 {
            Self::Small
        } else {
            Self::Usual
        }
    }

    pub fn control(self) -> f32 {
        match self {
            Self::Usual => 52.0,
            Self::Small => 40.0,
        }
    }

    pub fn dock(self) -> f32 {
        self.control() + 20.0
    }

    pub fn segments(self) -> f32 {
        match self {
            Self::Usual => 44.0,
            Self::Small => 36.0,
        }
    }

    pub fn thumbnail(self) -> f32 {
        match self {
            Self::Usual => 84.0,
            Self::Small => 60.0,
        }
    }

    /// How wide the list of the series is, with the words below the thumbnails. It takes what is
    /// free beside the thumbnails and nothing of the images: panels are placed by their size.
    pub fn series(self) -> f32 {
        match self {
            Self::Usual => 104.0,
            Self::Small => 68.0,
        }
    }

    pub fn edge(self) -> f32 {
        match self {
            Self::Usual => EDGE,
            Self::Small => 12.0,
        }
    }
}

pub fn radius(points: f32) -> CornerRadius {
    CornerRadius::same(points.round().clamp(0.0, 255.0) as u8)
}

/// Of cards.
pub const CARD: f32 = 20.0;
/// Of thumbnails, as a share of their side.
pub const ROUND: f32 = 0.2;

/// Remembers that a processor draws the pictures: then there are no shadows, which cover large
/// areas several times.
pub fn set_software(ctx: &Context, on: bool) {
    ctx.data_mut(|d| d.insert_temp(Id::unique("look-software"), on));
}

pub fn is_software(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(Id::unique("look-software")))
        .unwrap_or(false)
}

/// The ground of what floats: dense glass with a fine light edge.
pub fn shape(ctx: &Context, rect: Rect, round: f32) -> Shape {
    let round = radius(round);
    let mut shapes = Vec::new();
    if !is_software(ctx) {
        let shadow = Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(110),
        };
        shapes.push(Shape::from(shadow.as_shape(rect, round)));
    }
    shapes.push(Shape::rect_filled(rect, round, glass()));
    let edge = Stroke::new(1.0, Color32::from_white_alpha(0x1f));
    shapes.push(Shape::rect_stroke(rect, round, edge, StrokeKind::Inside));
    Shape::Vec(shapes)
}

pub fn float(painter: &Painter, rect: Rect, round: f32) {
    painter.add(shape(painter.ctx(), rect, round));
}
