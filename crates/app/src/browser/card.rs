//! A series as a card with its picture, for the study list and the viewer.

use super::Thumbnails;
use crate::theme::{DIM, HOVER, IMAGE, PANEL, RADIUS, SELECTED, SMALL, TEXT, font, line};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Pos2, Rect, Response, Role, Sense, Ui, Vec2, WidgetInfo,
    pos2, vec2,
};
use viewer_library::SeriesRow;

pub fn series_card(
    ui: &mut Ui,
    series: &SeriesRow,
    selected: bool,
    thumbnails: &mut Thumbnails,
) -> egui::Response {
    let next = ui.next_widget_position();
    let visible = ui.is_rect_visible(egui::Rect::from_min_size(next, CARD));
    let (picture, failed) = match &series.representative {
        Some(frame) if visible => thumbnails.get((frame.image, frame.source.frame)),
        _ => (None, false),
    };
    let placeholder = match series.frame_count {
        0 => "No images",
        _ if failed => "No preview",
        _ => "",
    };
    let detail = match series.frame_count {
        0 => format!("{} files", series.image_count),
        1 => "1 image".to_owned(),
        n => format!("{n} images"),
    };
    card(
        ui,
        &Card {
            picture,
            placeholder,
            title: &series_title(series),
            detail: format!("{}  {detail}", series.modality).trim(),
            selected,
        },
    )
}

fn series_title(series: &SeriesRow) -> String {
    let mut title = match series.series_number {
        Some(n) => format!("{n}  "),
        None => String::new(),
    };
    title += match (series.description.as_str(), series.protocol.as_str()) {
        ("", "") => "Series",
        ("", protocol) => protocol,
        (description, _) => description,
    };
    if !series.split_label.is_empty() {
        title += &format!(" ({})", series.split_label);
    }
    title
}

struct Card<'a> {
    picture: Option<&'a egui::TextureHandle>,
    /// Shown while there is no picture.
    placeholder: &'a str,
    title: &'a str,
    detail: &'a str,
    selected: bool,
}

pub const CARD: Vec2 = vec2(124.0, 150.0);

/// A series: picture, description and number of images.
fn card(ui: &mut Ui, card: &Card) -> Response {
    let (rect, response) = ui.allocate_exact_size(CARD, Sense::click_and_drag());
    response.widget_info(|| {
        WidgetInfo::selected(
            Role::Button,
            true,
            card.selected,
            format!("{} {}", card.title, card.detail),
        )
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let fill = match () {
        _ if card.selected => SELECTED,
        _ if response.hovered() => HOVER,
        _ => PANEL,
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, RADIUS, fill);
    let image = Rect::from_min_size(rect.min + vec2(4.0, 4.0), vec2(116.0, 108.0));
    painter.rect_filled(image, 2.0, IMAGE);
    match card.picture {
        Some(texture) => {
            let size = texture.resolution_vec2();
            let scale = (image.width() / size.x).min(image.height() / size.y);
            let place = Rect::from_center_size(image.center(), size * scale);
            let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
            painter.image(texture.id(), place, uv, Color32::WHITE);
        }
        None => {
            painter.text(
                image.center(),
                Align2::CENTER_CENTER,
                card.placeholder,
                font(SMALL),
                DIM,
            );
        }
    }
    let title = line(ui, card.title, SMALL, TEXT, rect.width() - 10.0);
    let detail = line(ui, card.detail, SMALL, DIM, rect.width() - 10.0);
    painter.galley(pos2(rect.left() + 5.0, image.bottom() + 4.0), title, TEXT);
    painter.galley(pos2(rect.left() + 5.0, image.bottom() + 19.0), detail, DIM);
    response.on_hover_cursor(CursorIcon::PointingHand)
}
