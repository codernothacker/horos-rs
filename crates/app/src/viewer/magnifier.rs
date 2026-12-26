//! The magnifying glass: a part of the image under the pointer, larger. It is the same image
//! with the same window, colours, overlays and series on top, drawn by the same code.

use super::cell::Cell;
use super::gpu::Gfx;
use super::text::image_text;
use super::tile::{Content, TileInput};
use super::{StudyView, ViewContext, ViewRequest};
use crate::look::search;
use crate::roi::Canvas;
use crate::theme;
use eframe::egui::{Align2, Color32, CursorIcon, Rect, Response, Stroke, StrokeKind, Ui, vec2};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use viewer_engine::{Command, Viewport, Zoom};

const FACTORS: [f64; 5] = [2.0, 3.0, 4.0, 6.0, 8.0];
const RANGE: [f64; 2] = [1.5, 10.0];
/// Edges in points.
const SIZES: [(&str, f32); 3] = [("Small", 160.0), ("Medium", 240.0), ("Large", 360.0)];

/// Remembered between starts.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Magnifier {
    /// How much larger than the image in the tile.
    pub factor: f64,
    pub size: f32,
}

impl Default for Magnifier {
    fn default() -> Self {
        Self {
            factor: 3.0,
            size: 240.0,
        }
    }
}

impl Magnifier {
    /// Whatever is in the file.
    fn usable(self) -> Self {
        let usual = Self::default();
        let [least, most] = RANGE;
        let (factor, size) = (self.factor, self.size);
        Self {
            factor: if factor.is_finite() {
                factor
            } else {
                usual.factor
            }
            .clamp(least, most),
            size: if size.is_finite() { size } else { usual.size }.clamp(100.0, 600.0),
        }
    }
}

/// The glass as it is on the screen.
#[derive(Clone, Debug)]
pub struct Lens {
    /// Of the image under it.
    pub cell: usize,
    /// In points.
    pub rect: Rect,
    /// Left, top, width and height in screen pixels.
    pub place: [u32; 4],
    pub viewport: Viewport,
    /// How much larger it is drawn in fact.
    pub factor: f64,
}

/// The glass on an image whose size and whose pointer are in screen pixels: its left, top,
/// width and height, how the image is drawn in it, and how much larger that is. The pixel
/// under the pointer stays below it, also at the edge, where the glass is cut.
fn glass(
    image: &Viewport,
    pointer: [f64; 2],
    how: Magnifier,
    scale: f64,
) -> Option<([f64; 4], Viewport, f64)> {
    let size = image.size();
    let half = (f64::from(how.size) * scale / 2.0).round();
    let side = |i: usize| {
        let at = pointer[i].round();
        [(at - half).max(0.0), (at + half).min(size[i].floor())]
    };
    let ([left, right], [top, bottom]) = (side(0), side(1));
    let (width, height) = (right - left, bottom - top);
    if width < 8.0 || height < 8.0 {
        return None;
    }
    let before = image.view()?.zoom;
    let mut large = image.clone();
    large.apply_unrecorded(Command::ZoomAbout {
        factor: how.factor,
        anchor: pointer,
    });
    let zoom = large.view()?.zoom;
    let middle = large.screen_to_pixel([left + width / 2.0, top + height / 2.0])?;
    large.set_margins([0.0; 4]);
    large.resize([width, height]);
    large.apply_unrecorded(Command::SetZoom(Zoom::Scale(zoom)));
    large.apply_unrecorded(Command::SetCenter(Some(middle)));
    Some(([left, top, width, height], large, zoom / before))
}

impl Content {
    /// Draws the glass where the pointer is, and says where ROIs have to be drawn in it.
    fn magnify(
        &mut self,
        ui: &Ui,
        rect: Rect,
        response: &Response,
        input: &TileInput,
    ) -> Option<Canvas> {
        let pointer = response.hover_pos()?;
        let scale = f64::from(ui.pixels_per_point());
        let pt = |v: f64| (v / scale) as f32;
        let mut images = self.canvases(rect, scale);
        let places = self.places(rect, scale);
        let at = places.iter().position(|(r, _)| r.contains(pointer))?;
        let (image, area) = places[at];
        let cell = self.cells().get(at)?;
        let shown = cell.viewport(&self.viewport, [area.width, area.height])?;
        let on = (pointer - image.min) * scale as f32;
        let how = input.settings.magnifier.usable();
        let on = [on.x, on.y].map(f64::from);
        let ([left, top, width, height], viewport, factor) = glass(&shown, on, how, scale)?;
        let lens = Rect::from_min_size(
            image.min + vec2(pt(left), pt(top)),
            vec2(pt(width), pt(height)),
        );
        let over = self.over().filter(|_| !self.is_joined());
        if !cell.paint_lens(ui, lens, &viewport, over, input.gfx) {
            return None;
        }
        let canvas = images.iter().position(|c| c.rect == image);
        let canvas = canvas.map(|i| images.swap_remove(i));
        let view = viewport.view()?;
        let canvas = canvas.map(|c| {
            let mut large = Canvas::new(c.place, c.frame, lens, view, [width, height], scale);
            large.fused = c.fused;
            large
        });
        self.lens = Some(Lens {
            cell: at,
            rect: lens,
            place: [area.x + left, area.y + top, width, height].map(|v| v as u32),
            viewport,
            factor,
        });
        canvas
    }

    /// Its edge, and how much larger the image is in it.
    fn frame_lens(&self, ui: &Ui) {
        let Some(lens) = &self.lens else {
            return;
        };
        let painter = ui.painter().with_clip_rect(lens.rect.expand(2.0));
        let edge = |width, color| {
            let line = Stroke::new(width, color);
            painter.rect_stroke(lens.rect, 0.0, line, StrokeKind::Outside);
        };
        edge(2.0, Color32::BLACK);
        edge(1.0, theme::ACCENT);
        let at = lens.rect.center_bottom() - vec2(0.0, 5.0);
        let text = format!("{} x", (lens.factor * 10.0).round() / 10.0);
        image_text(
            &painter,
            at,
            Align2::CENTER_BOTTOM,
            text,
            12.0,
            theme::ACCENT,
        );
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    }

    /// The glass that was drawn last.
    pub fn lens(&self) -> Option<&Lens> {
        self.lens.as_ref()
    }

    /// Whether this turn of the wheel is for the glass.
    pub(super) fn turns_lens(&mut self, shift: bool, by: f32) -> bool {
        let mine = shift && self.lens.is_some();
        if mine {
            self.lens_turn += by;
        }
        mine
    }
}

impl StudyView {
    /// Switches it on or off.
    pub fn magnify(&mut self, on: bool) {
        self.tools.magnifier = on;
    }

    /// Over the image and its ROIs, and below the warnings. Not while something is dragged or
    /// drawn: then the image itself has to be seen.
    pub(super) fn magnifier(
        &mut self,
        ui: &Ui,
        tile: usize,
        rect: Rect,
        response: &Response,
        input: &TileInput,
    ) -> f32 {
        let on = self.tools.magnifier
            && self.rois.tool().is_none()
            && !self.dragging
            && !response.is_pointer_button_down_on();
        let Some(content) = self.tiles[tile].content_mut() else {
            return 0.0;
        };
        content.lens = None;
        let turned = std::mem::take(&mut content.lens_turn);
        if !on {
            return 0.0;
        }
        if let Some(canvas) = content.magnify(ui, rect, response, input) {
            self.rois.paint_lens(ui, canvas, &input.settings.rois);
        }
        if let Some(content) = self.tiles[tile].content() {
            content.frame_lens(ui);
        }
        turned
    }

    pub(super) fn turn_magnifier(ui: &Ui, turned: f32, cx: &mut ViewContext) {
        if turned == 0.0 {
            return;
        }
        let now = cx.settings.magnifier.usable();
        let factor = now.factor * f64::from(turned.clamp(-10.0, 10.0) * 0.2).exp();
        let factor = (factor * 10.0).round() / 10.0;
        cx.settings.magnifier = Magnifier { factor, ..now }.usable();
        cx.requests.push(ViewRequest::SaveSettings);
        ui.ctx().request_repaint();
    }

    pub(super) fn magnifier_entries(&mut self, ui: &mut Ui, how: &mut Magnifier) {
        search::sub(ui, "Magnifying Glass", |ui| {
            let mut on = self.tools.magnifier;
            let entry = ui.checkbox(&mut on, "Magnifying Glass");
            if entry.on_hover_text("Under the pointer (Z)").clicked() {
                self.magnify(on);
            }
            ui.separator();
            for factor in FACTORS {
                let text = format!("Magnification {factor} x");
                if ui.radio(how.factor == factor, text).clicked() {
                    how.factor = factor;
                    self.magnify(true);
                }
            }
            ui.separator();
            for (name, size) in SIZES {
                let text = format!("{name} Glass");
                if ui.radio(how.size == size, text).clicked() {
                    how.size = size;
                    self.magnify(true);
                }
            }
        });
    }
}

impl Cell {
    /// The image on the screen again, larger and in another place.
    fn paint_lens(
        &self,
        ui: &Ui,
        rect: Rect,
        viewport: &Viewport,
        over: Option<&super::fusion::Over>,
        gfx: Option<&Arc<Gfx>>,
    ) -> bool {
        // Without a GPU there is only the place, for tests.
        let there = self.on_screen().is_some();
        there && (gfx.is_none() || self.paint_with(&self.lens, ui, rect, viewport, over, gfx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_engine::ImageInfo;
    use viewer_types::{Frame, Pixels};

    fn image(size: [f64; 2]) -> Viewport {
        let (width, height) = (100, 80);
        let frame = Frame {
            width,
            height,
            pixels: Pixels::Gray(vec![0.0; 8000].into()),
            inverted: false,
            geometry: None,
            pixel_spacing: None,
            default_window: None,
            voi_function: Default::default(),
            voi_lut: None,
        };
        let loaded = viewer_engine::LoadedFrame::new(frame, Arc::default());
        let mut viewport = Viewport::new(1, size);
        viewport.set_image(ImageInfo::of(&loaded));
        viewport
    }

    const HOW: Magnifier = Magnifier {
        factor: 3.0,
        size: 60.0,
    };

    /// The pixel under the pointer is the same in the glass, and its neighbours are three times
    /// as far away, also with a turned and flipped image and at the edge.
    #[test]
    fn the_point_under_the_pointer_stays() {
        let mut turned = image([400.0, 300.0]);
        for command in [
            Command::SetZoom(Zoom::Scale(2.5)),
            Command::Rotate(0.4),
            Command::FlipHorizontal,
            Command::Pan { dx: 20.0, dy: -7.0 },
        ] {
            assert!(turned.apply(command));
        }
        let mut beside = image([400.0, 300.0]);
        beside.set_margins([50.0, 10.0, 0.0, 30.0]);
        for viewport in [turned, beside] {
            for at in [[200.0, 150.0], [3.4, 295.0], [399.0, 20.0]] {
                let (place, large, factor) = glass(&viewport, at, HOW, 2.0).unwrap();
                assert!((factor - 3.0).abs() < 1e-9);
                let [left, top, width, height] = place;
                assert!(left >= 0.0 && top >= 0.0);
                assert!(left + width <= 400.0 && top + height <= 300.0);
                assert!(width <= 120.0 && height <= 120.0);
                let inside = |p: [f64; 2]| [p[0] - left, p[1] - top];
                for by in [[0.0, 0.0], [6.0, 0.0], [0.0, 9.0]] {
                    let moved = [at[0] + by[0], at[1] + by[1]];
                    let near = [at[0] + by[0] / 3.0, at[1] + by[1] / 3.0];
                    let found = large.screen_to_pixel(inside(moved)).unwrap();
                    let wanted = viewport.screen_to_pixel(near).unwrap();
                    for (f, w) in found.iter().zip(wanted) {
                        assert!((f - w).abs() < 1e-6, "{found:?} {wanted:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_glass_has_its_size_in_the_middle() {
        let (place, large, _) = glass(&image([400.0, 300.0]), [200.0, 150.0], HOW, 2.0).unwrap();
        assert_eq!(place, [140.0, 90.0, 120.0, 120.0]);
        assert_eq!(large.size(), [120.0, 120.0]);
        assert!(glass(&image([400.0, 300.0]), [900.0, 150.0], HOW, 2.0).is_none());
        let bad = Magnifier {
            factor: f64::NAN,
            size: 1e9,
        };
        assert_eq!((bad.usable().factor, bad.usable().size), (3.0, 600.0));
    }
}
