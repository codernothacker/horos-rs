//! All ROIs of the study beside the images, and the statistics and the histogram of the
//! selected one.

use super::images::{Facts, Place};
use super::values::{self, Pixels, number};
use super::{Rois, paint};
use crate::theme;
use eframe::egui::epaint::Mesh;
use eframe::egui::{self, Align2, Rect, Response, RichText, Sense, Stroke, Ui, Vec2, pos2, vec2};
use std::collections::HashMap;
use std::sync::Arc;
use viewer_engine::PixelUnit;
use viewer_library::SeriesId;
use viewer_roi::{Histogram, HistogramSpec, Roi, Shape, Stats};
use viewer_roi_tools::{ImageKey, RoiId, Tool};

pub const WIDTH: f32 = 290.0;
const ROW: f32 = 34.0;
/// One for each bar.
pub const BINS: HistogramSpec = HistogramSpec {
    bins: 64,
    range: None,
};

/// What the list has, for one state of the document.
#[derive(Default)]
pub struct Rows {
    of: Option<(u64, u64)>,
    rows: Vec<(RoiId, ImageKey, String)>,
    /// The first value of an ROI.
    short: HashMap<RoiId, (Arc<Roi>, String)>,
}

pub fn kind(shape: &Shape) -> &'static str {
    match shape {
        Shape::Length { .. } => "Length",
        Shape::Arrow { .. } => "Arrow",
        Shape::Angle { .. } => "Angle",
        Shape::Cobb { .. } => "Cobb angle",
        Shape::Axis(_) => "Bone axis",
        Shape::Perpendicular { .. } => "Perpendicular distance",
        Shape::Rect { .. } => "Rectangle",
        Shape::Oval { .. } => "Oval",
        Shape::ClosedPolygon(_) => "Closed polygon",
        Shape::OpenPolygon(_) => "Open polygon",
        Shape::Pencil(_) => "Pencil",
        Shape::Point(_) => "Point",
        Shape::Text { .. } => "Text",
        Shape::Brush(_) => "Brush",
        Shape::Layer(_) => "Layer",
    }
}

pub fn has_area(shape: &Shape) -> bool {
    values::shows_pixels(shape) && !matches!(shape, Shape::Point(_))
}

/// The first value without its name, when the ROI is called the same.
fn once<'a>(name: &str, value: &'a str) -> &'a str {
    match value.strip_prefix(name) {
        Some(rest) if !name.is_empty() && rest.starts_with(' ') => rest.trim_start(),
        _ => value,
    }
}

#[test]
fn the_kind_is_told_once() {
    assert_eq!(once("Length", "Length 2.561 cm"), "2.561 cm");
    assert_eq!(once("Cobb angle", "Cobb angle 29.8\u{b0}"), "29.8\u{b0}");
    assert_eq!(once("Lesion", "Length 2.561 cm"), "Length 2.561 cm");
    assert_eq!(once("Len", "Length 2.561 cm"), "Length 2.561 cm");
    assert_eq!(once("", "Area 1 cm\u{b2}"), "Area 1 cm\u{b2}");
}

impl Rois {
    fn rows(&mut self) {
        let of = (self.document.revision(), self.ordered);
        if self.rows.of == Some(of) {
            return;
        }
        self.rows.of = Some(of);
        let order = self.order.as_deref();
        let at = |key: &ImageKey| order?.find(self.images.place(*key)?);
        let mut keys: Vec<ImageKey> = self.document.images().collect();
        // Those that are nowhere come last.
        keys.sort_by_key(|key| (at(key).is_none(), at(key), *key));
        let mut rows = Vec::new();
        for key in keys {
            let place = self.images.place(key);
            let name = match (order, place) {
                (Some(order), Some(place)) => order.name(place),
                _ => String::new(),
            };
            let ids = self.document.rois(key).map(|r| r.0);
            rows.extend(ids.map(|id| (id, key, name.clone())));
        }
        self.rows.rows = rows;
        let document = &self.document;
        self.rows
            .short
            .retain(|id, s| super::same_roi(document, *id, &s.0));
    }

    fn short(&mut self, id: RoiId, key: ImageKey, roi: &Arc<Roi>) -> String {
        if let Some((_, text)) = self.rows.short.get(&id) {
            return text.clone();
        }
        let Some(facts) = self.images.facts(key) else {
            return String::new();
        };
        let first = values::geometry(roi, facts).into_iter().next();
        let text = first.unwrap_or_default();
        let kept = (Arc::clone(roi), text.clone());
        self.rows.short.insert(id, kept);
        text
    }

    /// The image that the user wants to see, once.
    pub fn take_jump(&mut self) -> Option<(SeriesId, Place)> {
        self.jump.take()
    }

    /// Shows an image by its number in the whole series on the screen, from 0, whatever part of
    /// it is shown now. For tests and `--flow`.
    pub fn go_to_image(&mut self, number: usize) -> Option<()> {
        let key = self.active_canvas()?.key;
        let here = self.images.place(key)?.clone();
        let series = self.order.as_ref()?.series_of(&here)?;
        self.jump = Some((series.id, series.places.get(number)?.clone()));
        Some(())
    }

    /// Selects an ROI and shows its image.
    pub fn show_roi(&mut self, id: RoiId, add: bool) {
        self.finish_form();
        if self.tool.is_none() {
            self.set_tool(Some(Tool::Select));
        }
        let mut ids: Vec<RoiId> = Vec::new();
        if add {
            ids.extend(self.editor.selection().iter().filter(|i| **i != id));
        }
        if !add || !self.editor.selection().contains(&id) {
            ids.push(id);
        }
        self.editor.select(ids);
        let place = self.document.image_of(id);
        let place = place.and_then(|key| self.images.place(key)).cloned();
        let series = |p: &Place| Some(self.order.as_ref()?.series_of(p)?.id);
        if let Some(place) = place.filter(|_| !add)
            && let Some(series) = series(&place)
        {
            self.jump = Some((series, place));
        }
    }

    pub fn list(&mut self, ui: &mut Ui) {
        self.rows();
        ui.horizontal(|ui| {
            let n = self.rows.rows.len();
            ui.strong(super::store::count(n, "ROI", "ROIs"));
        });
        let details = 300.0_f32.min(ui.available_height() * 0.6);
        let mut chosen = None;
        egui::ScrollArea::vertical()
            .id_salt("roi-list")
            .auto_shrink([false, false])
            .max_height((ui.available_height() - details).max(ROW))
            .show_rows(ui, ROW, self.rows.rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for i in range {
                    let (id, key, place) = self.rows.rows[i].clone();
                    let Some(roi) = self.document.get(id).cloned() else {
                        continue;
                    };
                    let short = self.short(id, key, &roi);
                    if self.row(ui, id, &roi, &place, &short) {
                        chosen = Some(id);
                    }
                }
            });
        if let Some(id) = chosen {
            let add = ui.input(|i| i.modifiers.command);
            self.show_roi(id, add);
        }
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("roi-details")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Lines of text and no buttons: close together, the histogram is in sight.
                ui.spacing_mut().interact_size.y = 14.0;
                ui.spacing_mut().item_spacing.y = 2.0;
                self.details(ui);
            });
    }

    fn row(&self, ui: &mut Ui, id: RoiId, roi: &Roi, place: &str, short: &str) -> bool {
        let size = vec2(ui.available_width(), ROW);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let on = self.editor.selection().contains(&id);
        let name = match (&roi.shape, roi.name.as_str()) {
            (Shape::Text { text, .. }, "") => text.as_str(),
            (shape, "") => kind(shape),
            (_, name) => name,
        };
        // A name can have several lines.
        let name = name.lines().next().unwrap_or_default();
        let short = once(name, short);
        response.widget_info(|| {
            let text = format!("{name}, {short}, {place}");
            egui::WidgetInfo::selected(egui::Role::Button, true, on, text)
        });
        if ui.is_rect_visible(rect) {
            let painter = ui.painter_at(rect);
            if on {
                painter.rect_filled(rect, theme::RADIUS, theme::SELECTED);
            } else if response.hovered() || response.has_focus() {
                painter.rect_filled(rect, theme::RADIUS, theme::HOVER);
            }
            let dot = pos2(rect.left() + 9.0, rect.top() + 11.0);
            painter.circle_filled(dot, 4.0, paint::color_of(roi));
            let font = theme::font(theme::SMALL);
            let left = rect.left() + 20.0;
            let line = |y, text: &str, color| {
                let at = pos2(left, rect.top() + y);
                painter.text(at, Align2::LEFT_TOP, text, font.clone(), color);
            };
            let top = match short {
                "" => name.to_owned(),
                short => format!("{name}   {short}"),
            };
            line(3.0, &top, theme::TEXT);
            line(18.0, place, theme::DIM);
        }
        response.clicked()
    }

    /// Of the ROI that is selected alone.
    fn details(&mut self, ui: &mut Ui) {
        let mut selected = self.editor.selection().iter();
        let id = match (selected.next(), selected.next()) {
            (Some(id), None) => *id,
            (None, _) => {
                ui.weak("Select an ROI to see its statistics");
                return;
            }
            _ => {
                ui.weak("Several ROIs are selected");
                return;
            }
        };
        let (Some(roi), Some(key)) = (self.document.get(id).cloned(), self.document.image_of(id))
        else {
            return;
        };
        let place = self.images.place(key).cloned();
        self.know(&[key]);
        let facts = self.images.facts(key).cloned();
        let (Some(facts), Some(place)) = (facts, place) else {
            ui.weak("The image is not described yet, or cannot be read");
            return;
        };
        for line in values::geometry(&roi, &facts) {
            ui.label(line);
        }
        if !values::shows_pixels(&roi.shape) {
            return;
        }
        // The outline in the document is not the one under the pointer.
        if self.editor.is_active() {
            ui.weak("Pixel values: \u{2026}");
            return;
        }
        if self.slab_on(key).is_some() {
            ui.colored_label(theme::WARN, super::slab::ALONE);
        }
        let complete = self.count_pixels(id, &roi, &place, None, true);
        let measured = self.measured.get(&id);
        let measured = measured.filter(|m| Arc::ptr_eq(&m.of, &roi));
        match measured.map(|m| (&m.result, &m.histogram)) {
            Some((Ok(stats), histogram)) => {
                table(ui, stats, &facts);
                if let (Some(Ok(histogram)), false) =
                    (histogram, matches!(roi.shape, Shape::Point(_)))
                {
                    let look = Bars {
                        size: vec2(WIDTH, 90.0),
                        chosen: None,
                    };
                    let unit = values::unit_of(&facts);
                    if let (bars, Some(bin)) = bars(ui, histogram, unit, look) {
                        let text = super::graphs::of_bin(histogram, bin, &facts);
                        bars.on_hover_text_at_pointer(text);
                    }
                }
            }
            Some((Err(why), _)) => {
                ui.label(format!("Pixel values: {why}"));
            }
            None if complete => {
                for line in values::statistics(&roi, &facts, Pixels::Unreadable) {
                    ui.label(line);
                }
            }
            None => {
                ui.weak("Pixel values: \u{2026}");
            }
        }
    }
}

/// Every number of the statistics. The unit is in the head of its column.
fn table(ui: &mut Ui, stats: &Stats, facts: &Facts) {
    let suv = facts.header.suv_factor;
    let suv = suv.filter(|_| facts.header.unit != PixelUnit::SuvBodyWeight);
    egui::Grid::new("roi-statistics")
        .num_columns(3)
        .spacing([14.0, 2.0])
        .show(ui, |ui| {
            ui.weak("");
            ui.weak(values::unit_of(facts));
            if suv.is_some() {
                ui.weak("SUV");
            }
            ui.end_row();
            let mut line = |what: &str, value: Option<f64>, scales: bool| {
                ui.label(what);
                ui.label(value.map_or("\u{2013}".into(), number));
                if let Some(factor) = suv.filter(|_| scales) {
                    ui.label(value.map_or("\u{2013}".into(), |v| number(v * factor)));
                }
                ui.end_row();
            };
            line("Mean", Some(stats.mean), true);
            line("Standard deviation", stats.sd, true);
            line("Median", Some(stats.median), true);
            line("Minimum", Some(stats.min), true);
            line("Maximum", Some(stats.max), true);
            line("Sum", Some(stats.sum), true);
        });
    let shape = |v: Option<f64>| v.map_or("\u{2013}".into(), number);
    ui.label(format!("{} pixels", stats.count));
    ui.label(format!(
        "Skewness {}   Excess kurtosis {}",
        shape(stats.skewness),
        shape(stats.kurtosis)
    ));
}

/// How a histogram is drawn.
pub struct Bars {
    /// Not wider than there is room.
    pub size: Vec2,
    /// In another colour.
    pub chosen: Option<usize>,
}

/// Returns the bar that is pointed at.
pub fn bars(
    ui: &mut Ui,
    histogram: &Histogram,
    unit: &str,
    look: Bars,
) -> (Response, Option<usize>) {
    ui.add_space(4.0);
    let size = vec2(ui.available_width().min(look.size.x), look.size.y);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, theme::IMAGE);
    // The largest count is written above the bars.
    let mut inner = rect.shrink(3.0);
    inner.min.y += theme::SMALL + 2.0;
    let most = histogram.counts.iter().copied().max().unwrap_or(0).max(1);
    let count = super::store::count(most as usize, "pixel", "pixels");
    painter.hline(inner.x_range(), inner.top(), Stroke::new(0.5, theme::DIM));
    painter.text(
        rect.left_top() + vec2(4.0, 1.0),
        egui::Align2::LEFT_TOP,
        count,
        theme::font(theme::SMALL),
        theme::DIM,
    );
    let step = inner.width() / histogram.counts.len().max(1) as f32;
    let mut mesh = Mesh::default();
    for (i, n) in histogram.counts.iter().enumerate().filter(|(_, n)| **n > 0) {
        // One pixel is still to be seen beside many.
        let height = (inner.height() * *n as f32 / most as f32).max(1.0);
        let left = inner.left() + i as f32 * step;
        let bar = Rect::from_min_max(
            pos2(left, inner.bottom() - height),
            pos2(left + (step - 0.5).max(0.5), inner.bottom()),
        );
        let on = look.chosen == Some(i);
        mesh.add_colored_rect(bar, if on { theme::WARN } else { theme::ACCENT });
    }
    painter.add(mesh);
    let edge = |i: usize| number(histogram.first + histogram.width * i as f64);
    let hovered = response.hover_pos().filter(|at| inner.contains(*at));
    let hovered = hovered.map(|at| {
        let i = ((at.x - inner.left()) / step) as usize;
        i.min(histogram.counts.len().saturating_sub(1))
    });
    if let Some(i) = hovered {
        let x = inner.left() + (i as f32 + 0.5) * step;
        painter.vline(x, inner.y_range(), Stroke::new(1.0, theme::DIM));
    }
    ui.horizontal(|ui| {
        let small = |text: String| RichText::new(text).size(theme::SMALL).color(theme::DIM);
        ui.label(small(edge(0)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let last = edge(histogram.counts.len());
            ui.label(small(format!("{last} {unit}")));
        });
    });
    (response, hovered)
}
