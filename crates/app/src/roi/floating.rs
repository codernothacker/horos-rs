//! The panels of the ROI commands that float over the images, as the other controls do.

use super::Rois;
use crate::look::widgets;
use crate::theme;
use crate::viewer;
use eframe::egui::{self, Align, Align2, Area, Order, RichText, ScrollArea, Ui, vec2};

const WIDTH: f32 = 300.0;

impl Rois {
    /// Beside the edge of the active image, until it is moved, and never over the controls above
    /// and below the images. False when it was closed.
    pub(super) fn floating(
        &self,
        ui: &Ui,
        name: &'static str,
        title: &str,
        content: impl FnOnce(&mut Ui),
    ) -> bool {
        self.floating_on(ui, Align::Min, name, title, content)
    }

    /// At first on this side of the image.
    pub(super) fn floating_on(
        &self,
        ui: &Ui,
        side: Align,
        name: &'static str,
        title: &str,
        content: impl FnOnce(&mut Ui),
    ) -> bool {
        let ctx = ui.ctx();
        let window = ctx.content_rect();
        let free = self.active_canvas().map_or(ui.max_rect(), |c| c.room);
        let free = free.intersect(window);
        let rooms = self.on_screen.iter().map(|c| c.1.room);
        let images = rooms
            .fold(free, |all, room| all.union(room))
            .intersect(window);
        let narrow = images.width() < 900.0;
        let id = ui.scope_id().with(("roi-floating", name, narrow));
        let mut rows = images.y_range();
        // The bar with the properties of ROIs may lie on the images.
        for wide in viewer::places_taken(ctx) {
            if wide.width() > 400.0 && wide.top() > images.center().y {
                rows.max = rows.max.min(wide.top() - 6.0);
            }
        }
        // In a narrow window the texts of the image are on the left, so it is on the right
        // there, below the name of the patient.
        let (at, pivot) = if narrow {
            rows.min = (rows.min + 52.0).min(rows.max - 150.0);
            let at = egui::pos2(images.right() - 44.0, rows.max);
            (at, Align2::RIGHT_BOTTOM)
        } else {
            // Below the date and the name of the series.
            rows.min = (rows.min + 100.0).min(rows.max - 300.0);
            match side {
                Align::Max => (free.right_center() - vec2(26.0, 0.0), Align2::RIGHT_CENTER),
                _ => (free.left_center() + vec2(26.0, 0.0), Align2::LEFT_CENTER),
            }
        };
        // The small pictures of the series are left of the images.
        let may = egui::Rect::from_x_y_ranges(images.left()..=window.right(), rows);
        let mut open = true;
        let area = Area::new(id)
            .order(Order::Middle)
            .pivot(pivot)
            .default_pos(at)
            .movable(true)
            .constrain_to(may)
            .fade_in(false);
        let shown = area.show(ctx, |ui| {
            viewer::floating_style(ui);
            widgets::card(ui, |ui| {
                ui.set_width(WIDTH);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(title).strong());
                    let right = egui::Layout::right_to_left(egui::Align::Center);
                    ui.with_layout(right, |ui| {
                        let hint = format!("Close {title}");
                        open = !theme::tool(ui, theme::Close, false, &hint).clicked();
                    });
                });
                ui.add_space(2.0);
                let most = (rows.span() - 66.0).max(150.0);
                // Without the second line it would never get higher than it was at first.
                ScrollArea::vertical()
                    .max_height(most)
                    .min_scrolled_height(most)
                    .show(ui, |ui| content(ui));
            });
        });
        viewer::take_place(ctx, shown.response.rect);
        open
    }
}

/// A sentence that may need several lines.
pub fn told(ui: &mut Ui, text: impl Into<String>, color: egui::Color32) {
    ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
}
