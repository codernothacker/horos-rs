//! A series as a picture, for the series beside the images.

use super::{Thumbnails, words};
use crate::look;
use crate::roi::is_roi_series;
use crate::theme::{DIM, IMAGE, SMALL, font};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Pos2, Rect, Response, Ui, Vec2, emath::GuiRounding, pos2,
};
use viewer_library::SeriesRow;

/// A series: its picture, with description and number of images when the mouse is on it. `frame`
/// is for a series that is on the screen.
pub fn series_thumbnail(
    ui: &mut Ui,
    series: &SeriesRow,
    side: f32,
    frame: Option<Color32>,
    thumbnails: &mut Thumbnails,
) -> Response {
    let title = words::series(series);
    let is_rois = is_roi_series(series);
    let detail = match series.frame_count {
        n if is_rois || n == 0 => words::count(series.image_count.into(), "file", "files"),
        n => words::count(n.into(), "image", "images"),
    };
    let detail = format!("{}  {detail}", series.modality);
    let rois = if is_rois { ", ROIs" } else { "" };
    let mut name = format!("{title} {}{rois}", detail.trim());
    let place = Rect::from_min_size(ui.cursor().min, Vec2::splat(side));
    let space = (side * ui.pixels_per_point()) as u32;
    let view = if is_rois || !ui.is_rect_visible(place) {
        // Their pixels are masks, and no image.
        Default::default()
    } else {
        thumbnails.get(series, [space, space])
    };
    if let Some(note) = view.note {
        name += &format!(", picture shows {note}");
    }
    let instead = match series.frame_count {
        _ if is_rois => "ROIs",
        0 => "No images",
        _ if view.failed => "No preview",
        _ => "",
    };
    let response = look::widgets::thumbnail(ui, side, view.texture, frame, instead, &name);
    let mut hint = format!("{title}\n{}", detail.trim());
    if let Some(note) = view.note {
        hint += &format!("\nThe picture shows {note}. The middle image cannot be read.");
    }
    if !series.comment.is_empty() {
        hint += &format!("\nComment: {}", series.comment);
    }
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(hint)
}

/// A small picture in the middle of its space, or words instead of it.
pub(super) fn picture(ui: &Ui, space: Rect, texture: Option<&egui::TextureHandle>, instead: &str) {
    let painter = ui.painter();
    painter.rect_filled(space, 2.0, IMAGE);
    let Some(texture) = texture else {
        let middle = space.center();
        painter.text(middle, Align2::CENTER_CENTER, instead, font(SMALL), DIM);
        return;
    };
    let scale = ui.pixels_per_point();
    let size = texture.resolution_vec2() / scale;
    let fit = (space.width() / size.x).min(space.height() / size.y);
    // A picture that was made for this space keeps its pixels.
    let size = if fit < 1.0 + 1.5 / size.max_elem() / scale {
        size * fit.min(1.0)
    } else {
        size * fit
    };
    let place = Rect::from_center_size(space.center(), size);
    let place = Rect::from_min_size(place.min.round_to_pixels(scale), size);
    let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    painter.image(texture.id(), place, uv, Color32::WHITE);
}
