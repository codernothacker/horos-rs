//! A series as a picture, for the series beside the images.

use super::{Thumbnails, words};
use crate::look;
use crate::roi::is_roi_series;
use eframe::egui::{Color32, CursorIcon, Rect, Response, Ui, Vec2};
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
        0 if crate::documents::may_have(series) => "Document",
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
