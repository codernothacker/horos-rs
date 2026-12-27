//! The panels of the ROI commands that float over the images, as the other controls do.

use super::Rois;
use crate::look::widgets;
use crate::theme;
use crate::viewer;
use eframe::egui::{self, Align, Align2, Area, Order, Rect, RichText, ScrollArea, Ui, vec2};

const WIDTH: f32 = 300.0;

/// Where a panel was put, so that it gets another place with another size of the window.
#[derive(Clone, Copy)]
struct Put {
    images: Rect,
    pivot: Align2,
    /// The images take their places in the first frames after it.
    frames: u8,
    /// By the user, to where it is now.
    moved: bool,
    /// The height of what is always seen.
    foot: f32,
    /// The lowest place that it had, above the bar of the tools.
    low: f32,
}

impl Rois {
    /// Beside the edge of the active image, until it is moved, and never over the controls above
    /// and below the images. False when it was closed.
    pub(super) fn floating(
        &self,
        ui: &Ui,
        name: &'static str,
        title: &'static str,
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
        title: &'static str,
        content: impl FnOnce(&mut Ui),
    ) -> bool {
        let nothing = |_: &mut Ui, (): &mut ()| {};
        let content = |ui: &mut Ui, (): &mut ()| content(ui);
        self.floating_with_foot(ui, side, [name, title], &mut (), content, nothing)
    }

    /// At first on this side of the image, and with content of this width.
    pub(super) fn floating_wide(
        &self,
        ui: &Ui,
        side: Align,
        title: &'static str,
        width: f32,
        content: impl FnOnce(&mut Ui),
    ) -> bool {
        let nothing = |_: &mut Ui, (): &mut ()| {};
        let content = |ui: &mut Ui, (): &mut ()| content(ui);
        self.floating_of(ui, side, [title, title], width, &mut (), content, nothing)
    }

    /// `foot` is what is said and pressed at the end. It is always seen, also when the window is
    /// too low for all of `content`.
    pub(super) fn floating_with_foot<S>(
        &self,
        ui: &Ui,
        side: Align,
        [name, title]: [&'static str; 2],
        state: &mut S,
        content: impl FnOnce(&mut Ui, &mut S),
        foot: impl FnOnce(&mut Ui, &mut S),
    ) -> bool {
        self.floating_of(ui, side, [name, title], WIDTH, state, content, foot)
    }

    #[allow(clippy::too_many_arguments)]
    fn floating_of<S>(
        &self,
        ui: &Ui,
        side: Align,
        [name, title]: [&'static str; 2],
        width: f32,
        state: &mut S,
        content: impl FnOnce(&mut Ui, &mut S),
        foot: impl FnOnce(&mut Ui, &mut S),
    ) -> bool {
        let ctx = ui.ctx();
        let window = ctx.content_rect();
        let free = self.active_canvas().map_or(ui.max_rect(), |c| c.room);
        let free = free.intersect(window);
        let rooms = self.on_screen.iter().map(|c| c.1.room);
        let images = rooms
            .fold(free, |all, room| all.union(room))
            .intersect(window);
        // A window of 1000 points is not, with the list of the series beside the images.
        let narrow = images.width() < 880.0;
        let id = ui.scope_id().with(("roi-floating", name, narrow));
        let mut rows = images.y_range();
        // The bar with the properties of ROIs may lie on the images.
        for wide in viewer::places_taken(ctx) {
            if wide.width() > 400.0 && wide.top() > images.center().y {
                rows.max = rows.max.min(wide.top() - 6.0);
            }
        }
        // The bar goes when the pointer leaves it, perhaps on its way to a button here. So its
        // place stays free, and nothing moves.
        let before: Option<Put> = ctx.data(|d| d.get_temp(id));
        if let Some(before) = before.filter(|b| b.images == images && b.frames > 3) {
            rows.max = rows.max.min(before.low);
        }
        let low_now = rows.max;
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
        let rect = ctx.memory(|m| m.area_rect(id));
        let covers = |rect: Rect| {
            let seen = self.selected_extent();
            seen.is_some_and(|seen| seen.intersect(rect).is_positive())
        };
        let frames = match before {
            Some(b) if b.images == images => b.frames.saturating_add(1),
            _ => 0,
        };
        let resized = frames < 3;
        let mut moved = before.is_some_and(|b| b.moved);
        // It stays where the user has put it, but not over the ROI that it tells about.
        let mut to = None;
        // Another ROI can be selected or drawn below it. It does not go away from the pointer.
        let rests = ctx.input(|i| {
            let at = i.pointer.latest_pos();
            !i.pointer.any_down() && !at.zip(rect).is_some_and(|(at, r)| r.contains(at))
        });
        let hides = !resized && !moved && rests && rect.is_some_and(&covers);
        if hides || resized && !(moved && rect.is_some_and(|r| !covers(r))) {
            moved = false;
            let size = rect.map_or(vec2(width + 24.0, may.height()), |r| r.size());
            let middle = |of: Rect, side: Align| match side {
                Align::Max => (of.right_center() - vec2(26.0, 0.0), Align2::RIGHT_CENTER),
                _ => (of.left_center() + vec2(26.0, 0.0), Align2::LEFT_CENTER),
            };
            let low = egui::pos2(images.left() + 44.0, rows.max);
            // Last beside the active image, when that is too small for both.
            let places = match narrow {
                true => vec![(at, pivot), (low, Align2::LEFT_BOTTOM)],
                false => vec![
                    (at, pivot),
                    middle(free, Align::Max),
                    middle(free, Align::Min),
                    middle(images, Align::Max),
                    middle(images, Align::Min),
                ],
            };
            let rect_at = |(at, pivot): (egui::Pos2, Align2)| {
                let rect = pivot.anchor_size(at, size);
                let y = rect.top().min(may.bottom() - size.y).max(may.top());
                let x = rect.left().min(may.right() - size.x).max(may.left());
                Rect::from_min_size(egui::pos2(x, y), size)
            };
            let best = places.iter().find(|place| !covers(rect_at(**place)));
            to = match best.copied() {
                None if hides => None,
                best => Some(best.unwrap_or((at, pivot))),
            };
        }
        let (at, mut pivot) = match to {
            Some(to) => to,
            None => (at, before.map_or(pivot, |b| b.pivot)),
        };
        let mut area = Area::new(id)
            .order(Order::Middle)
            .pivot(pivot)
            .default_pos(at)
            .movable(true)
            .constrain_to(may)
            .fade_in(false);
        if to.is_some() {
            area = area.current_pos(at);
        } else if pivot != Align2::LEFT_TOP
            && let Some(rect) = rect
        {
            // From now on what is added at the end moves nothing that is above it.
            pivot = Align2::LEFT_TOP;
            area = area.pivot(pivot).current_pos(rect.left_top());
        }
        let mut foot_height = 0.0;
        let shown = area.show(ctx, |ui| {
            viewer::floating_style(ui);
            widgets::card(ui, |ui| {
                ui.set_width(width.min(may.width() - 24.0));
                ui.horizontal(|ui| {
                    ui.label(RichText::new(title).strong());
                    let right = egui::Layout::right_to_left(egui::Align::Center);
                    ui.with_layout(right, |ui| {
                        let hint = format!("Close {title}");
                        open = !theme::tool(ui, theme::Close, false, &hint).clicked();
                    });
                });
                ui.add_space(2.0);
                let foot_before = before.map_or(0.0, |b| b.foot);
                let most = (rows.span() - 66.0).max(150.0);
                let most = (most - foot_before).max(80.0);
                // Without the second line it would never get higher than it was at first.
                ScrollArea::vertical()
                    .max_height(most)
                    .min_scrolled_height(most)
                    .show(ui, |ui| content(ui, state));
                let from = ui.cursor().top();
                foot(ui, state);
                foot_height = (ui.min_rect().bottom() - from).max(0.0);
                if (foot_height - foot_before).abs() > 1.0 {
                    ui.ctx().request_repaint();
                }
            });
        });
        let moved = moved || shown.response.dragged();
        ctx.data_mut(|d| {
            d.insert_temp(
                id,
                Put {
                    images,
                    pivot,
                    frames,
                    moved,
                    foot: foot_height,
                    low: low_now,
                },
            )
        });
        viewer::take_place(ctx, shown.response.rect);
        open
    }
}

/// As [`told`], with room for this many lines, so that what is below keeps its place.
pub fn told_in(ui: &mut Ui, lines: u8, text: impl Into<String>, color: egui::Color32) {
    let line = ui.text_style_height(&egui::TextStyle::Body);
    ui.scope(|ui| {
        ui.set_min_height(line * f32::from(lines));
        told(ui, text, color);
    });
}

/// A sentence that may need several lines.
pub fn told(ui: &mut Ui, text: impl Into<String>, color: egui::Color32) {
    ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
}
