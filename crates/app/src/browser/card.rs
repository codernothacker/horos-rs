//! A series as a picture, for the series beside the images.

use super::{Thumbnails, words};
use crate::look::{self, DIM, INK, WARN, Weight, widgets};
use crate::roi::is_roi_series;
use eframe::egui::{Color32, CursorIcon, Rect, Response, Role, Sense, Ui, WidgetInfo, vec2};
use viewer_library::SeriesRow;

/// How a series is shown.
#[derive(Clone, Copy)]
pub struct Card<'a> {
    pub width: f32,
    /// Of the picture.
    pub side: f32,
    /// For a series that is on the screen.
    pub frame: Option<Color32>,
    /// The date of its study, and the colour for it, where other studies are in the same list.
    pub of: Option<(&'a str, Color32)>,
}

/// Of the words with a series.
const SIZE: f32 = 12.0;

/// A series: its picture, and below it what it is and the number of its images. Also returns
/// where the picture is.
pub fn series_thumbnail(
    ui: &mut Ui,
    series: &SeriesRow,
    card: Card,
    thumbnails: &mut Thumbnails,
) -> (Response, Rect) {
    let Card { width, side, .. } = card;
    let title = words::series(series);
    let is_rois = is_roi_series(series);
    let detail = match series.frame_count {
        n if is_rois || n == 0 => words::count(series.image_count.into(), "file", "files"),
        n => words::count(n.into(), "image", "images"),
    };
    let detail = format!("{}  {detail}", series.modality);
    let rois = if is_rois { ", ROIs" } else { "" };
    let mut name = format!("{title} {}{rois}", detail.trim());
    if let Some((date, _)) = card.of {
        name = format!("{date}: {name}");
    }
    let other = series.merged_from.as_ref().is_some_and(|m| m.other_patient);
    let whose = if other { WARN } else { INK };
    let line = |ui: &Ui, words: &str, color, rows| {
        widgets::lines(ui, words, SIZE, Weight::Medium, color, width, rows)
    };
    let of = card.of.map(|(date, color)| line(ui, date, color, 1));
    let texts = [line(ui, &title, whose, 2), line(ui, detail.trim(), DIM, 1)];
    let above = of.as_ref().map_or(0.0, |g| g.size().y + 3.0);
    let below = 4.0 + texts.iter().map(|g| g.size().y).sum::<f32>();
    let size = vec2(width, above + side + below);
    let (all, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let place = Rect::from_min_size(all.min + vec2(1.0, above), vec2(side, side));
    let space = (side * ui.pixels_per_point()) as u32;
    let is_visible = ui.is_rect_visible(all);
    let view = if is_rois || !is_visible {
        // Their pixels are masks, and no image.
        Default::default()
    } else {
        thumbnails.get(series, [space, space])
    };
    if let Some(note) = view.note {
        name += &format!(", picture shows {note}");
    }
    let (enabled, on) = (ui.is_enabled(), card.frame.is_some());
    response.widget_info(|| WidgetInfo::selected(Role::Button, enabled, on, &name));
    if response.gained_focus() {
        response.scroll_to_me(None);
    }
    let instead = match series.frame_count {
        _ if is_rois => "ROIs",
        0 if crate::documents::may_have(series) => "Document",
        0 => "No images",
        _ if view.failed => "No preview",
        _ => "",
    };
    if is_visible {
        look::widgets::framed(ui, &response, place, view.texture, card.frame, instead);
        if let Some(of) = of {
            ui.painter().galley(all.min, of, INK);
        }
        let mut at = place.left_bottom() + vec2(-1.0, 4.0);
        for text in texts {
            let height = text.size().y;
            ui.painter().galley(at, text, INK);
            at.y += height;
        }
    }
    let mut hint = format!("{title}\n{}", detail.trim());
    if let Some((date, _)) = card.of {
        hint = format!("Study of {date}\n{hint}");
    }
    if let Some(note) = view.note {
        hint += &format!("\nThe picture shows {note}. The middle image cannot be read.");
    }
    if !series.comment.is_empty() {
        hint += &format!("\nComment: {}", series.comment);
    }
    let response = response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(hint);
    (response, place)
}
