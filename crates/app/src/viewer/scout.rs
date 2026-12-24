//! The whole body in small, with the place of the image that is shown. It is only there when
//! something else has loaded the series as a volume: for this alone nothing is loaded.

use super::StudyView;
use crate::look::{self, DIM, INK, Weight, text};
use eframe::egui::{
    self, Color32, ColorImage, Context, Pos2, Rect, Role, Sense, Shape, Stroke, TextureHandle,
    TextureOptions, Ui, Vec2, WidgetInfo, pos2, vec2,
};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use viewer_library::SeriesId;
use viewer_mpr::SeriesVolume;
use viewer_types::PlaneGeometry;

/// Pixels of the picture along its longer side.
const SIDE: f64 = 168.0;
/// Points through the body for each pixel.
const DEPTH: u32 = 96;

type Vec3 = [f64; 3];

/// From where the body is looked at: from the front, or from the left for images that are
/// seen from the front themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum From {
    Front,
    Left,
}

impl From {
    fn for_image(plane: &PlaneGeometry) -> Self {
        let normal = plane.normal().map(f64::abs);
        if normal[1] > normal[0] && normal[1] > normal[2] {
            Self::Left
        } else {
            Self::Front
        }
    }

    /// Which axes of the patient go to the right and through the body.
    fn axes(self) -> [usize; 2] {
        match self {
            Self::Front => [0, 1],
            Self::Left => [1, 0],
        }
    }
}

/// A part of space with the pixels of its picture.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Frame {
    from: From,
    low: Vec3,
    high: Vec3,
}

impl Frame {
    fn new(volume: &SeriesVolume, from: From) -> Self {
        let grid = volume.grid();
        let ends = grid.dims().map(|n| [-0.5, f64::from(n) - 0.5]);
        let (mut low, mut high) = ([f64::MAX; 3], [f64::MIN; 3]);
        for corner in 0..8 {
            let voxel = std::array::from_fn(|i| ends[i][corner >> i & 1]);
            let at = grid.to_patient(voxel);
            for i in 0..3 {
                low[i] = low[i].min(at[i]);
                high[i] = high[i].max(at[i]);
            }
        }
        Self { from, low, high }
    }

    /// Of the picture, by the real shape of the body.
    fn size(&self) -> [usize; 2] {
        let across = self.from.axes()[0];
        let wide = self.high[across] - self.low[across];
        let high = self.high[2] - self.low[2];
        let scale = SIDE / wide.max(high).max(1.0);
        [wide, high].map(|v| (v * scale).round().max(1.0) as usize)
    }

    /// 0 to 1 in the picture. The head is at the top.
    fn place(&self, at: Vec3) -> [f64; 2] {
        let across = self.from.axes()[0];
        let part = |i: usize| (at[i] - self.low[i]) / (self.high[i] - self.low[i]);
        [part(across), 1.0 - part(2)]
    }

    /// The brightest value behind each pixel.
    fn picture(&self, volume: &SeriesVolume) -> ColorImage {
        let [across, through] = self.from.axes();
        let size = self.size();
        let part = |i: usize, n: usize, of: usize| {
            self.low[i] + (n as f64 + 0.5) / of as f64 * (self.high[i] - self.low[i])
        };
        let mut values = Vec::with_capacity(size[0] * size[1]);
        for row in 0..size[1] {
            for column in 0..size[0] {
                let mut at = [0.0; 3];
                at[across] = part(across, column, size[0]);
                at[2] = part(2, size[1] - 1 - row, size[1]);
                let points = (0..DEPTH).filter_map(|n| {
                    at[through] = part(through, n as usize, DEPTH as usize);
                    volume.sample(at).map(|s| s.value)
                });
                let points = points.filter(|v| v.is_finite());
                values.push(points.fold(f64::MIN, f64::max));
            }
        }
        let mut sorted: Vec<f64> = values.iter().copied().filter(|v| *v > f64::MIN).collect();
        sorted.sort_by(f64::total_cmp);
        let at = |part: f64| sorted.get((part * sorted.len() as f64) as usize).copied();
        let (dark, light) = (at(0.03).unwrap_or(0.0), at(0.995).unwrap_or(1.0));
        let range = (light - dark).max(1e-9);
        let gray = |v: &f64| {
            let v = ((v - dark) / range).clamp(0.0, 1.0);
            (v.powf(1.4) * 235.0) as u8
        };
        ColorImage::from_gray(size, &values.iter().map(gray).collect::<Vec<_>>())
    }
}

/// The picture of one series.
pub struct Scout {
    series: SeriesId,
    frame: Frame,
    picture: Picture,
}

enum Picture {
    Making(Receiver<ColorImage>),
    Ready(TextureHandle),
    Failed,
}

impl Scout {
    fn begin(series: SeriesId, volume: &Arc<SeriesVolume>, from: From, ctx: &Context) -> Self {
        let frame = Frame::new(volume, from);
        let (send, picture) = channel();
        let (volume, ctx) = (Arc::clone(volume), ctx.clone());
        let work = move || {
            // Nobody waits for it when the study is closed.
            let _ = send.send(frame.picture(&volume));
            ctx.request_repaint();
        };
        let started = std::thread::Builder::new().name("scout".into()).spawn(work);
        let picture = started.map_or(Picture::Failed, |_| Picture::Making(picture));
        Self {
            series,
            frame,
            picture,
        }
    }

    fn texture(&mut self, ctx: &Context) -> Option<&TextureHandle> {
        if let Picture::Making(receiver) = &self.picture {
            self.picture = match receiver.try_recv() {
                Ok(image) => {
                    let texture = ctx.load_texture("scout", image, TextureOptions::LINEAR);
                    Picture::Ready(texture)
                }
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => Picture::Failed,
            };
        }
        match &self.picture {
            Picture::Ready(texture) => Some(texture),
            _ => None,
        }
    }
}

impl StudyView {
    /// Has something to show, and makes it when the volume is there for the first time.
    pub(super) fn has_scout(
        &mut self,
        ctx: &Context,
        loaded: Option<&(SeriesId, Arc<SeriesVolume>)>,
    ) -> bool {
        let Some((series, plane)) = self.scout_plane() else {
            return false;
        };
        let from = From::for_image(&plane);
        let is_it = |s: &Scout| s.series == series && s.frame.from == from;
        if !self.scout.as_ref().is_some_and(is_it) {
            let Some((_, volume)) = loaded.filter(|l| l.0 == series) else {
                return false;
            };
            self.scout = Some(Scout::begin(series, volume, from, ctx));
        }
        let scout = self.scout.as_mut();
        scout.is_some_and(|s| s.texture(ctx).is_some())
    }

    fn scout_plane(&self) -> Option<(SeriesId, PlaneGeometry)> {
        let content = self.active()?;
        let shown = content.cells().first()?.on_screen()?;
        Some((content.row.id, shown.frame.frame.geometry?))
    }

    /// The card, with the outline of the image that is shown.
    pub(super) fn scout(&mut self, ui: &mut Ui, color: Color32) {
        let Some((_, plane)) = self.scout_plane() else {
            return;
        };
        let Some(content) = self.active() else {
            return;
        };
        let number = content.viewport.state().frame + 1;
        let count = content.viewport.frame_count();
        let [columns, rows] = content
            .viewport
            .image()
            .map_or([1.0; 2], |i| i.size.map(f64::from));
        let Some(scout) = &mut self.scout else {
            return;
        };
        let frame = scout.frame;
        let Some(texture) = scout.texture(ui.ctx()) else {
            return;
        };
        let picture = texture.resolution_vec2();
        let words = 24.0;
        let size = vec2(SIDE as f32, picture.y) + vec2(24.0, 24.0 + words);
        let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
        let place = format!("{number} of {count}");
        response.widget_info(|| {
            let name = format!("Place in the body: image {place}");
            WidgetInfo::labeled(Role::Image, true, name)
        });
        look::float(ui.painter(), rect, 22.0);
        let at = pos2(rect.center().x, rect.top() + 12.0 + picture.y / 2.0);
        let at = Rect::from_center_size(at, picture);
        egui::Image::new((texture.id(), picture))
            .corner_radius(look::radius(8.0))
            .paint_at(ui, at);
        let on_picture = |p: Vec3| -> Pos2 {
            let [x, y] = frame.place(p);
            at.min + Vec2::new(x as f32, y as f32) * picture
        };
        let corners = [
            [-0.5, -0.5],
            [columns - 0.5, -0.5],
            [columns - 0.5, rows - 0.5],
            [-0.5, rows - 0.5],
        ];
        let corners = corners.map(|[x, y]| on_picture(plane.pixel_to_patient(x, y)));
        let painter = ui.painter().with_clip_rect(at.expand(3.0));
        for (width, color) in [(4.0, Color32::from_black_alpha(0x90)), (2.0, color)] {
            let line = Stroke::new(width, color);
            painter.add(Shape::closed_line(corners.to_vec(), line));
        }
        let y = rect.bottom() - 10.0 - words / 2.0;
        let ends = [rect.left() + 14.0, rect.right() - 14.0];
        for (x, words, align, weight, color) in [
            (
                ends[0],
                "Place",
                egui::Align2::LEFT_CENTER,
                Weight::Semi,
                INK,
            ),
            (
                ends[1],
                &place,
                egui::Align2::RIGHT_CENTER,
                Weight::Medium,
                DIM,
            ),
        ] {
            let font = text(look::SMALL, weight);
            ui.painter().text(pos2(x, y), align, words, font, color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_from_the_front_are_shown_from_the_side() {
        let plane = |row_dir: Vec3, col_dir: Vec3| PlaneGeometry {
            origin: [0.0; 3],
            row_dir,
            col_dir,
            col_spacing: 1.0,
            row_spacing: 1.0,
        };
        let axial = plane([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let coronal = plane([1.0, 0.0, 0.0], [0.0, 0.0, -1.0]);
        let sagittal = plane([0.0, 1.0, 0.0], [0.0, 0.0, -1.0]);
        assert_eq!(From::for_image(&axial), From::Front);
        assert_eq!(From::for_image(&coronal), From::Left);
        assert_eq!(From::for_image(&sagittal), From::Front);
    }

    #[test]
    fn the_head_is_at_the_top_and_shapes_are_real() {
        let frame = Frame {
            from: From::Front,
            low: [-100.0, -50.0, 0.0],
            high: [100.0, 50.0, 400.0],
        };
        assert_eq!(frame.size(), [84, 168]);
        assert_eq!(frame.place([-100.0, 0.0, 400.0]), [0.0, 0.0]);
        assert_eq!(frame.place([0.0, 0.0, 100.0]), [0.5, 0.75]);
        let left = Frame {
            from: From::Left,
            ..frame
        };
        assert_eq!(left.size(), [42, 168]);
        assert_eq!(left.place([0.0, 50.0, 0.0]), [1.0, 1.0]);
    }
}
