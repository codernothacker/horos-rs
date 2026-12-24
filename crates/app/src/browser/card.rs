//! A series as a card with its picture, and the row of cards below the table.

use super::{Browser, BrowserContext, Thumbnails, words};
use crate::roi::is_roi_series;
use crate::theme::{
    self, DIM, HOVER, IMAGE, PANEL, RADIUS, SELECTED, SMALL, TEXT, WARN, font, line,
};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, Pos2, Rect, Response, Role, Sense, Ui, Vec2, WidgetInfo,
    emath::GuiRounding, pos2, vec2,
};
use viewer_library::SeriesRow;

pub const CARD: Vec2 = vec2(124.0, 150.0);
/// Room for the picture, in points.
const PICTURE: Vec2 = vec2(116.0, 108.0);

/// What is known about a series elsewhere in the window.
#[derive(Clone, Copy, PartialEq)]
pub enum Mark {
    None,
    Selected,
    /// In the view that is used.
    Active,
    /// In another view.
    Shown,
}

impl From<bool> for Mark {
    fn from(selected: bool) -> Self {
        if selected { Self::Selected } else { Self::None }
    }
}

/// A series: picture, description and number of images.
pub fn series_card(
    ui: &mut Ui,
    series: &SeriesRow,
    mark: impl Into<Mark>,
    thumbnails: &mut Thumbnails,
) -> Response {
    let mark = mark.into();
    let selected = mark != Mark::None;
    let (rect, response) = ui.allocate_exact_size(CARD, Sense::click_and_drag());
    let title = words::series(series);
    let is_rois = is_roi_series(series);
    let detail = match series.frame_count {
        _ if is_rois => words::count(series.image_count.into(), "file", "files"),
        0 => words::count(series.image_count.into(), "file", "files"),
        n => words::count(n.into(), "image", "images"),
    };
    let detail = format!("{}  {detail}", series.modality);
    let detail = detail.trim();
    let spoken = |note: &str| {
        let rois = if is_rois { ", ROIs" } else { "" };
        let text = format!("{title} {detail}{rois}{note}");
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, &text));
    };
    if !ui.is_rect_visible(rect) {
        spoken("");
        return response;
    }
    let fill = match () {
        _ if mark == Mark::Active => theme::SERIES_ACTIVE,
        _ if mark == Mark::Shown => theme::SERIES_SHOWN,
        _ if selected => SELECTED,
        _ if response.hovered() || response.has_focus() => HOVER,
        _ => PANEL,
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, RADIUS, fill);
    let scale = ui.pixels_per_point();
    let space = Rect::from_min_size(rect.min + vec2(4.0, 4.0), PICTURE);
    painter.rect_filled(space, 2.0, IMAGE);
    let view = if is_rois {
        // Their pixels are masks, and no image.
        Default::default()
    } else {
        thumbnails.get(series, [PICTURE.x, PICTURE.y].map(|v| (v * scale) as u32))
    };
    spoken(&match view.note {
        Some(note) => format!(", picture shows {note}"),
        None => String::new(),
    });
    match view.texture {
        Some(texture) => {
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
        None => {
            let text = match series.frame_count {
                _ if is_rois => "ROIs",
                0 => "No images",
                _ if view.failed => "No preview",
                _ => "",
            };
            let middle = space.center();
            painter.text(middle, Align2::CENTER_CENTER, text, font(SMALL), DIM);
        }
    }
    let left = rect.left() + 5.0;
    // The colours of the views are light.
    let light = matches!(mark, Mark::Active | Mark::Shown);
    let [text, dim, warn] = if light {
        [Color32::BLACK, Color32::from_gray(60), theme::WARN_ON_LIGHT]
    } else {
        [TEXT, DIM, WARN]
    };
    let name = line(ui, &title, SMALL, text, rect.width() - 10.0);
    // Which image it is, when it is not the middle one. Below, to hide nothing of it.
    let (detail, color) = match view.note {
        Some(note) => (format!("{} {note}", series.modality), warn),
        None => (detail.to_owned(), dim),
    };
    let below = line(ui, detail.trim(), SMALL, color, rect.width() - 10.0);
    painter.galley(pos2(left, space.bottom() + 4.0), name, text);
    painter.galley(pos2(left, space.bottom() + 19.0), below, color);
    let mut hint = String::new();
    if let Some(note) = view.note {
        hint = format!("The picture shows {note}. The middle image cannot be read.");
    }
    if !series.comment.is_empty() {
        let gap = if hint.is_empty() { "" } else { "\n" };
        hint += &format!("{gap}Comment: {}", series.comment);
    }
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if hint.is_empty() {
        response
    } else {
        response.on_hover_text(hint)
    }
}

impl Browser {
    pub(super) fn series(&mut self, ui: &mut Ui, cx: &mut BrowserContext) {
        let (study, series) = match &self.preview {
            Some((study, Ok(series))) => (*study, series.clone()),
            Some((_, Err(e))) => {
                let title = "The series cannot be read";
                theme::notice(ui, ui.max_rect(), title, e, theme::ERROR);
                return;
            }
            None if self.selection.focus().is_some() => return,
            None => {
                let text = "Select one study to see its series";
                theme::notice(ui, ui.max_rect(), text, "", theme::DIM);
                return;
            }
        };
        egui::ScrollArea::horizontal()
            .id_salt(("series", study))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for s in &series {
                        let on = self.series_selected.contains(&s.id);
                        let card = series_card(ui, s, on, cx.thumbnails);
                        if card.clicked() {
                            let add = ui.input(|i| i.modifiers.command);
                            if !add {
                                self.series_selected.clear();
                            }
                            if !self.series_selected.remove(&s.id) {
                                self.series_selected.insert(s.id);
                            }
                        }
                        if card.secondary_clicked() && !on {
                            self.series_selected = [s.id].into();
                        }
                        if card.double_clicked() && s.frame_count > 0 && !is_roi_series(s) {
                            self.open(study, Some(s.id), &mut cx.requests);
                        }
                        card.context_menu(|ui| self.series_actions(ui, cx));
                    }
                });
            });
    }
}
