//! An image on the screen, as the ROI tools see it.

use super::fused::Fused;
use super::images::Place;
use crate::viewer::Shades;
use eframe::egui::{Pos2, Rect, vec2};
use std::sync::Arc;
use viewer_engine::{LoadedFrame, ViewTransform};
use viewer_roi::Point;
use viewer_roi_tools::ImageKey;

/// One image in a tile, with the way between its pixels and the screen.
#[derive(Clone)]
pub struct Canvas {
    /// Set by [`super::Rois`], which gives out the keys.
    pub key: ImageKey,
    pub place: Place,
    pub frame: Arc<LoadedFrame>,
    /// In points.
    pub rect: Rect,
    /// The part of it where nothing floats, for the cards with the values.
    pub room: Rect,
    /// Where text is written on it, such as the sides, and what floats over it.
    pub texts: Vec<Rect>,
    /// How its values become grey or colours, for a layer of them.
    pub shades: Option<Shades>,
    /// The series that lies over it.
    pub fused: Option<Fused>,
    view: ViewTransform,
    /// In screen pixels.
    size: [f64; 2],
    /// Screen pixels per point.
    density: f64,
}

impl Canvas {
    pub fn new(
        place: Place,
        frame: Arc<LoadedFrame>,
        rect: Rect,
        view: ViewTransform,
        size: [f64; 2],
        density: f64,
    ) -> Self {
        Self {
            key: ImageKey(u64::MAX),
            place,
            frame,
            rect,
            room: rect,
            texts: Vec::new(),
            shades: None,
            fused: None,
            view,
            size,
            density,
        }
    }

    pub fn to_screen(&self, p: Point) -> Pos2 {
        let [x, y] = self.view.pixel_to_screen(self.size).apply([p.x, p.y]);
        self.rect.min + vec2((x / self.density) as f32, (y / self.density) as f32)
    }

    /// Whole numbers are the centres of pixels.
    pub fn to_image(&self, at: Pos2) -> Point {
        let at = at - self.rect.min;
        let at = [at.x, at.y].map(|v| f64::from(v) * self.density);
        let [x, y] = self.view.screen_to_pixel(self.size).apply(at);
        Point::new(x, y)
    }

    /// Points on the screen for each column and row.
    pub fn scale(&self) -> [f64; 2] {
        let map = self.view.pixel_to_screen(self.size);
        [[1.0, 0.0], [0.0, 1.0]].map(|v| {
            let [x, y] = map.vector(v);
            x.hypot(y) / self.density
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;
    use viewer_library::ImageId;
    use viewer_types::{Frame, FrameRef, Pixels};

    #[test]
    fn a_pixel_centre_is_where_the_image_has_it() {
        let view = ViewTransform {
            center: [15.5, 7.5],
            zoom: 3.0,
            rotation: 0.0,
            flip_h: false,
            flip_v: false,
            pixel_aspect: 1.0,
        };
        let frame = Frame {
            width: 32,
            height: 16,
            pixels: Pixels::Gray(vec![0.0; 512].into()),
            inverted: false,
            geometry: None,
            pixel_spacing: None,
            default_window: None,
            voi_function: Default::default(),
            voi_lut: None,
        };
        let frame = LoadedFrame::new(frame, Arc::default());
        let source = FrameRef {
            path: "x".into(),
            frame: 0,
        };
        let place = Place {
            image: ImageId(1),
            source,
        };
        let rect = Rect::from_min_size(pos2(10.0, 20.0), vec2(48.0, 24.0));
        // 96 x 48 screen pixels, at two for each point.
        let c = Canvas::new(place, Arc::new(frame), rect, view, [96.0, 48.0], 2.0);
        // The centre of the first pixel is 1.5 screen pixels from the corner.
        assert_eq!(c.to_screen(Point::new(0.0, 0.0)), pos2(10.75, 20.75));
        assert_eq!(c.to_image(pos2(10.75, 20.75)), Point::new(0.0, 0.0));
        assert_eq!(c.scale(), [1.5, 1.5]);
    }
}
