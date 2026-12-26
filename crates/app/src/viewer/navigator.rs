//! "Navigator Panel": all images of the series in small, in a strip above the tools.

use super::flat::Shades;
use super::shutter::Shutters;
use super::tile::Content;
use crate::look::{self, DIM, INK, SMALL, Weight, text};
use crate::theme;
use eframe::egui::{
    self, Align2, Color32, ColorImage, Rect, Role, ScrollArea, Sense, Stroke, StrokeKind,
    TextureHandle, TextureOptions, Ui, WidgetInfo, vec2,
};
use std::collections::HashMap;
use std::sync::Arc;
use viewer_engine::{Focus, FrameLoader, FrameStatus, LoadedFrame, Series};
use viewer_library::SeriesId;
use viewer_types::{Frame, FrameRef, Pixels};

/// Points of the picture of one image.
const SIDE: f32 = 84.0;
const SPACE: f32 = 8.0;
/// For the number below it.
const WORDS: f32 = 18.0;
/// The whole strip.
pub const HEIGHT: f32 = SIDE + WORDS + 20.0;
/// Pictures are kept for so many images, and made again for others.
const KEPT: usize = 600;

/// One image in small, with its values, so that the window can change.
/// Everything that a small image depends on.
#[derive(Clone, PartialEq)]
struct Look {
    shades: Shades,
    shutters: Shutters,
    /// Those of files are on.
    shutter: bool,
}

impl Look {
    fn of(content: &Content, shutter: bool) -> Self {
        Self {
            shades: Shades::of(&content.viewport),
            shutters: content.changes.shutter.clone(),
            shutter,
        }
    }
}

struct Small {
    image: Option<LoadedFrame>,
    texture: Option<(Look, TextureHandle)>,
    /// When it was seen last.
    used: u64,
}

pub struct Navigator {
    of: SeriesId,
    frames: usize,
    order: super::order::Order,
    phase: Option<usize>,
    series: Series,
    small: HashMap<FrameRef, Small>,
    /// Which image the strip was moved to.
    in_sight: Option<usize>,
    pass: u64,
}

impl Navigator {
    fn new(content: &Content, loader: &FrameLoader) -> Self {
        Self {
            of: content.row.id,
            frames: content.series.len(),
            order: content.order(),
            phase: content.key_images.phase(),
            series: loader.open(content.key_images.frames()),
            small: HashMap::new(),
            in_sight: None,
            pass: 0,
        }
    }

    /// Follows the active tile. Pictures stay when only the order is another one.
    pub fn follow(now: &mut Option<Self>, content: &Content, loader: &FrameLoader) {
        let same = |n: &Self| {
            n.of == content.row.id
                && n.frames == content.series.len()
                && n.order == content.order()
                && n.phase == content.key_images.phase()
        };
        if !now.as_ref().is_some_and(same) {
            let mut new = Self::new(content, loader);
            if let Some(old) = now.take().filter(|n| n.of == new.of) {
                new.small = old.small;
            }
            *now = Some(new);
        }
    }

    /// How wide the strip gets.
    pub fn width(&self, room: f32) -> f32 {
        let whole = self.frames as f32 * (SIDE + SPACE) - SPACE + 24.0;
        whole.min(room).max(SIDE + 24.0)
    }

    /// All images in sight have their picture.
    pub fn settled(&self) -> bool {
        self.small
            .values()
            .all(|s| s.used < self.pass || s.texture.is_some() || s.image.is_none())
            && self.pass > 0
            && !self.series_waits()
    }

    fn series_waits(&self) -> bool {
        self.small.values().filter(|s| s.used == self.pass).count() == 0
    }

    /// Returns the image that was clicked.
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        content: &Content,
        width: f32,
        color: Color32,
        shutter: bool,
    ) -> Option<usize> {
        self.pass += 1;
        let (rect, _) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::click());
        look::float(ui.painter(), rect, 22.0);
        let inner = rect.shrink2(vec2(12.0, 10.0));
        let current = content.viewport.state().frame;
        let on: Vec<usize> = content.frames_on_screen().map(|f| f.1).collect();
        let shades = Look::of(content, shutter);
        let mut clicked = None;
        let builder = egui::UiBuilder::new().max_rect(inner);
        ui.scope_builder(builder, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            ui.spacing_mut().scroll = egui::style::ScrollStyle::floating();
            // The wheel moves the strip, although it lies on its side.
            ui.style_mut().always_scroll_the_only_direction = true;
            let step = SIDE + SPACE;
            let mut area = ScrollArea::horizontal().auto_shrink(false);
            if self.in_sight != Some(current) {
                self.in_sight = Some(current);
                let middle = current as f32 * step + SIDE / 2.0 - inner.width() / 2.0;
                let most = (self.frames as f32 * step - SPACE - inner.width()).max(0.0);
                area = area.horizontal_scroll_offset(middle.clamp(0.0, most));
            }
            area.show_viewport(ui, |ui, seen| {
                ui.set_width(self.frames as f32 * step - SPACE);
                ui.set_height(SIDE + WORDS);
                let origin = ui.max_rect().min;
                let first = (seen.left() / step).floor().max(0.0) as usize;
                let last = ((seen.right() / step).ceil() as usize).min(self.frames);
                self.series.set_focus(Focus {
                    first,
                    count: last.saturating_sub(first).max(1),
                    direction: 0,
                    wrap: false,
                });
                for i in first..last {
                    let at = origin + vec2(i as f32 * step, 0.0);
                    if self.image(ui, content, at, i, on.contains(&i), &shades, color) {
                        clicked = Some(i);
                    }
                }
            });
        });
        self.forget();
        clicked
    }

    /// All images of the series in rows, as many as there is room for. Returns the one that was
    /// clicked.
    pub fn matrix(
        &mut self,
        ui: &mut Ui,
        content: &Content,
        room: egui::Vec2,
        color: Color32,
        shutter: bool,
    ) -> Option<usize> {
        self.pass += 1;
        let (step, height) = (SIDE + SPACE, SIDE + WORDS + SPACE);
        let columns = (room.x / step).floor().max(1.0) as usize;
        let columns = columns.min(self.frames.max(1));
        let current = content.viewport.state().frame;
        let on: Vec<usize> = content.frames_on_screen().map(|f| f.1).collect();
        let shades = Look::of(content, shutter);
        let mut clicked = None;
        let rows = self.frames.div_ceil(columns);
        let width = columns as f32 * step + 12.0;
        let mut area = ScrollArea::vertical()
            .max_height(room.y.max(height))
            .max_width(width)
            .auto_shrink([false, true]);
        if self.in_sight.is_none() {
            // It opens with the image that is shown.
            let row = (current / columns) as f32;
            area = area.vertical_scroll_offset((row * height - room.y / 2.0).max(0.0));
        }
        self.in_sight = Some(current);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        area.show_viewport(ui, |ui, seen| {
            ui.set_width(width);
            ui.set_height(rows as f32 * height);
            let origin = ui.max_rect().min;
            let first = (seen.top() / height).floor().max(0.0) as usize * columns;
            let last = (seen.bottom() / height).ceil() as usize * columns;
            let last = last.min(self.frames);
            self.series.set_focus(Focus {
                first,
                count: last.saturating_sub(first).max(1),
                direction: 0,
                wrap: false,
            });
            for i in first..last {
                let (row, column) = (i / columns, i % columns);
                let at = origin + vec2(column as f32 * step, row as f32 * height);
                if self.image(ui, content, at, i, on.contains(&i), &shades, color) {
                    clicked = Some(i);
                }
            }
        });
        self.forget();
        clicked
    }

    /// One image with its number. `on` when it is on the screen. Returns whether it was
    /// clicked.
    #[allow(clippy::too_many_arguments)]
    fn image(
        &mut self,
        ui: &Ui,
        content: &Content,
        at: egui::Pos2,
        i: usize,
        on: bool,
        shades: &Look,
        color: Color32,
    ) -> bool {
        let current = content.viewport.state().frame;
        let place = Rect::from_min_size(at, vec2(SIDE, SIDE));
        let response = ui.interact(
            place.with_max_y(place.bottom() + WORDS),
            ui.scope_id().with(("small", i)),
            Sense::click(),
        );
        let name = format!("Go to image {}", i + 1);
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, i == current, &name));
        self.picture(ui, place, i, shades);
        let line = match () {
            _ if i == current => Some((2.5, color)),
            _ if on => Some((1.5, color)),
            _ if response.hovered() => Some((1.5, DIM)),
            _ => None,
        };
        if let Some((width, color)) = line {
            ui.painter().rect_stroke(
                place,
                look::radius(8.0),
                Stroke::new(width, color),
                StrokeKind::Inside,
            );
        }
        let key = content.key_images.is_key(i);
        let ink = match () {
            _ if key => theme::KEY,
            _ if i == current => INK,
            _ => DIM,
        };
        let below = place.center_bottom() + vec2(0.0, WORDS / 2.0 + 1.0);
        let font = text(SMALL, Weight::Medium);
        let words = (i + 1).to_string();
        ui.painter()
            .text(below, Align2::CENTER_CENTER, words, font, ink);
        let clicked = response.clicked();
        if key {
            response.on_hover_text("Key image");
        }
        clicked
    }

    fn picture(&mut self, ui: &Ui, place: Rect, index: usize, shades: &Look) {
        let painter = ui.painter();
        painter.rect_filled(place, look::radius(8.0), Color32::BLACK);
        let Some(source) = self.series.frame_ref(index).cloned() else {
            return;
        };
        let words = |words: &str| {
            let font = text(SMALL, Weight::Medium);
            painter.text(place.center(), Align2::CENTER_CENTER, words, font, DIM);
        };
        let pass = self.pass;
        if !self.small.contains_key(&source) {
            let image = match self.series.get(index) {
                FrameStatus::Ready(frame) => Some(small(&frame)),
                FrameStatus::Failed(_) => None,
                _ => {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(100));
                    return words("\u{2026}");
                }
            };
            let texture = None;
            let used = pass;
            self.small.insert(
                source.clone(),
                Small {
                    image,
                    texture,
                    used,
                },
            );
        }
        let Some(small) = self.small.get_mut(&source) else {
            return;
        };
        small.used = pass;
        let Some(image) = &small.image else {
            return words("Not readable");
        };
        if small.texture.as_ref().is_none_or(|t| t.0 != *shades) {
            let size = [image.frame.width, image.frame.height].map(|n| n as usize);
            let shutter = shades.shutters.of(&image.header, shades.shutter);
            let cover = shutter.and_then(|s| s.cover(&image.header));
            let pixels = shades.shades.draw_covered(image, cover.as_ref());
            let pixels = pixels.unwrap_or_else(|| vec![0; size[0] * size[1] * 4]);
            let picture = ColorImage::from_rgba_unmultiplied(size, &pixels);
            let texture = ui
                .ctx()
                .load_texture("navigator", picture, TextureOptions::LINEAR);
            small.texture = Some((shades.clone(), texture));
        }
        if let Some((_, texture)) = &small.texture {
            // All of the image, with its real shape.
            let aspect = image.header.pixel_aspect;
            let aspect = if aspect.is_finite() && aspect > 0.0 {
                aspect
            } else {
                1.0
            } as f32;
            let size = texture.resolution_vec2() * vec2(1.0, aspect);
            let size = size * ((SIDE - 4.0) / size.max_elem().max(1.0));
            egui::Image::new((texture.id(), size))
                .paint_at(ui, Rect::from_center_size(place.center(), size));
        }
    }

    fn forget(&mut self) {
        if self.small.len() > KEPT {
            let old = self.pass.saturating_sub(1);
            self.small.retain(|_, s| s.used >= old);
        }
    }
}

/// Means of the pixels, at most as many as are drawn.
fn small(image: &Arc<LoadedFrame>) -> LoadedFrame {
    let frame = &image.frame;
    let [width, height] = [frame.width, frame.height].map(|n| n.max(1) as usize);
    let part = (width.max(height) as f32 / (1.5 * SIDE)).max(1.0);
    let size = [width, height].map(|n| ((n as f32 / part).round() as usize).max(1));
    let ends = |i: usize, of: usize, to: usize| {
        let from = i * of / to;
        from..((i + 1) * of / to).max(from + 1)
    };
    let places = (0..size[0] * size[1]).map(|i| {
        let columns = ends(i % size[0], width, size[0]);
        let rows = ends(i / size[0], height, size[1]);
        (columns, rows)
    });
    let pixels = match &frame.pixels {
        Pixels::Gray(values) => {
            let mean = |(columns, rows): (std::ops::Range<usize>, std::ops::Range<usize>)| {
                let (mut sum, mut count) = (0.0_f64, 0_u32);
                for y in rows {
                    for v in &values[y * width + columns.start..y * width + columns.end] {
                        if v.is_finite() {
                            sum += f64::from(*v);
                            count += 1;
                        }
                    }
                }
                (sum / f64::from(count)) as f32
            };
            Pixels::Gray(places.map(mean).collect())
        }
        Pixels::Rgba8(values) => {
            let mean = |(columns, rows): (std::ops::Range<usize>, std::ops::Range<usize>)| {
                let mut sums = [0_u32; 4];
                let count = (columns.len() * rows.len()) as u32;
                for y in rows {
                    for x in columns.clone() {
                        let at = (y * width + x) * 4;
                        for (s, v) in sums.iter_mut().zip(&values[at..at + 4]) {
                            *s += u32::from(*v);
                        }
                    }
                }
                sums.map(|s| (s / count) as u8)
            };
            Pixels::Rgba8(places.flat_map(mean).collect())
        }
    };
    let frame = Frame {
        width: size[0] as u32,
        height: size[1] as u32,
        pixels,
        ..frame.clone()
    };
    let mut made = LoadedFrame::new(frame, Arc::clone(&image.header));
    // The window begins as that of the image.
    (made.range, made.usual) = (image.range, image.usual);
    made
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_types::VoiFunction;

    #[test]
    fn small_images_have_the_means_of_the_large_ones() {
        let values: Vec<f32> = (0..400 * 200).map(|i| (i % 400) as f32).collect();
        let frame = Frame {
            width: 400,
            height: 200,
            pixels: Pixels::Gray(values.into()),
            inverted: false,
            geometry: None,
            pixel_spacing: None,
            default_window: None,
            voi_function: VoiFunction::Linear,
            voi_lut: None,
        };
        let made = small(&Arc::new(LoadedFrame::new(frame, Arc::default())));
        assert_eq!([made.frame.width, made.frame.height], [126, 63]);
        let Pixels::Gray(v) = &made.frame.pixels else {
            panic!()
        };
        // The first has the columns 0 to 2, and the last 396 to 399.
        assert_eq!([v[0], v[125]], [1.0, 397.5]);
        assert_eq!(made.range, Some([0.0, 399.0]));
    }
}
