//! Text on images.

use crate::theme::font;
use eframe::egui::{Align2, Color32, Painter, Pos2, Rect, vec2};

/// Text that stays readable on any image.
pub fn image_text(
    painter: &Painter,
    at: Pos2,
    align: Align2,
    text: impl ToString,
    size: f32,
    color: Color32,
) -> Rect {
    let galley = painter.layout_no_wrap(text.to_string(), font(size), color);
    let rect = align.anchor_size(at, galley.size());
    let px = 1.0 / painter.pixels_per_point();
    let shadow = Color32::from_black_alpha(230);
    for (x, y) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
        painter.galley_with_override_text_color(rect.min + vec2(x, y) * px, galley.clone(), shadow);
    }
    painter.galley(rect.min, galley, color);
    rect
}
