//! The shutter: what lies around the part of an image that is of interest is covered. It comes
//! from the file, or is the rectangle around an ROI. No value is changed by it.

use super::StudyView;
use super::settings::Settings;
use super::tile::Content;
use eframe::egui::{Color32, Mesh, Rect, Ui, vec2};
use serde::{Deserialize, Serialize};
use viewer_engine::{Affine2, Cover, Covering, FrameHeader, Viewport};
use viewer_roi::{Roi, Shape};

/// As in Horos.
pub(super) const NONE: &str = "Please first define a rectangle with a rectangular ROI.";

/// Of a tile, for all of its images.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shutters {
    /// Chosen for this tile. Otherwise the setting counts.
    on: Option<bool>,
    hand: Option<Hand>,
}

/// Set by the user. It is only for images of the size that it was set on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Hand {
    /// The first and the last one that stay free, from 0.
    columns: [u32; 2],
    rows: [u32; 2],
    size: [u32; 2],
}

impl Hand {
    /// Around an ROI. `None` when it does not reach into the image.
    fn around(roi: &Roi, size: [u32; 2]) -> Option<Self> {
        let [mut columns, mut rows] = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
        let mut add = |x: f64, y: f64| {
            columns = [columns[0].min(x), columns[1].max(x)];
            rows = [rows[0].min(y), rows[1].max(y)];
        };
        if let Shape::Brush(mask) = &roi.shape {
            let (x, y, width, height) = mask.bounds();
            if width == 0 || height == 0 {
                return None;
            }
            add(f64::from(x), f64::from(y));
            add(
                f64::from(x) + f64::from(width) - 1.0,
                f64::from(y) + f64::from(height) - 1.0,
            );
        } else {
            let ends = roi.outline().ends();
            ends.iter().for_each(|p| add(p.x, p.y));
        }
        let limit = |[from, to]: [f64; 2], count: u32| {
            let last = f64::from(count.checked_sub(1)?);
            // Not even one pixel of the image is in it.
            let is_there = from.is_finite() && to.is_finite() && to >= -0.5 && from <= last + 0.5;
            let whole = |v: f64| v.round().clamp(0.0, last) as u32;
            is_there.then(|| [whole(from), whole(to)])
        };
        Some(Self {
            columns: limit(columns, size[0])?,
            rows: limit(rows, size[1])?,
            size,
        })
    }

    fn covering(self) -> Covering {
        let both = |v: [u32; 2]| v.map(f64::from);
        Covering::by_hand(both(self.columns), both(self.rows))
    }
}

impl Shutters {
    /// What covers an image. `usual` is whether the shutters of files are on.
    pub fn of(&self, header: &FrameHeader, usual: bool) -> Option<Covering> {
        self.possible(header)
            .filter(|_| self.on.unwrap_or(usual || self.hand.is_some()))
    }

    /// The same, whether it is on or not.
    fn possible(&self, header: &FrameHeader) -> Option<Covering> {
        let size = [header.width, header.height];
        let by_hand = self.hand.filter(|h| h.size == size).map(Hand::covering);
        by_hand.or_else(|| {
            Some(Covering {
                shutter: header.shutter.clone()?,
                by_hand: false,
            })
        })
    }

    /// Those of the files alone.
    pub fn of_file(header: &FrameHeader, usual: bool) -> Option<Covering> {
        Self::default().of(header, usual)
    }

    /// "Shutter": around the selected ROI, or off, or the one of before again.
    fn toggle(&mut self, roi: Option<&Roi>, header: &FrameHeader, usual: bool) -> bool {
        let size = [header.width, header.height];
        let around = roi.and_then(|r| Hand::around(r, size));
        let is_on = self.of(header, usual).is_some();
        if around.is_some() && !(is_on && around == self.hand) {
            (self.hand, self.on) = (around, Some(true));
            return true;
        }
        if self.possible(header).is_none() {
            return false;
        }
        self.on = Some(!is_on);
        true
    }
}

/// The dots of an image that are covered, for a viewport.
pub(super) struct Drawn {
    size: [u32; 2],
    to_pixel: Affine2,
    areas: Vec<[u32; 4]>,
}

/// Covers the part of an image that is drawn in `rect`. `before` has what was worked out for the
/// tile and for the magnifying glass.
pub(super) fn paint(
    ui: &Ui,
    rect: Rect,
    viewport: &Viewport,
    cover: &Cover,
    before: &mut Vec<Drawn>,
) {
    let Some(view) = viewport.view() else {
        return;
    };
    let to_pixel = view.screen_to_pixel(viewport.size());
    let size = viewport.size().map(|v| v.round() as u32);
    let same = |d: &Drawn| d.size == size && d.to_pixel == to_pixel;
    let drawn = match before.iter().position(same) {
        Some(i) => before.remove(i),
        None => Drawn {
            size,
            to_pixel,
            areas: cover.areas(size, &to_pixel),
        },
    };
    let color = Color32::from_gray(cover.gray);
    // Between points and dots of the screen.
    let dot = rect.size() / vec2(size[0].max(1) as f32, size[1].max(1) as f32);
    let mut mesh = Mesh::default();
    for area in &drawn.areas {
        let [left, top, right, low] = area.map(|v| v as f32);
        let at = |x: f32, y: f32| rect.min + vec2(x, y) * dot;
        mesh.add_colored_rect(Rect::from_min_max(at(left, top), at(right, low)), color);
    }
    ui.painter().with_clip_rect(rect).add(mesh);
    before.insert(0, drawn);
    before.truncate(2);
}

impl Content {
    /// Whether the current image has a shutter that is on, and `None` when it has none.
    fn shutter(&self, settings: &Settings) -> Option<bool> {
        let header = self.file_header()?;
        let now = &self.changes.shutter;
        now.possible(&header)?;
        Some(now.of(&header, settings.shutter).is_some())
    }

    /// Brings back the shutter of the file, when the user has set another one.
    fn forget_shutter(&mut self) {
        self.changes.shutter = Shutters::default();
    }
}

impl StudyView {
    pub(super) fn is_shutter_on(&self, settings: &Settings) -> bool {
        let content = self.active();
        content.and_then(|c| c.shutter(settings)) == Some(true)
    }

    /// Says at the pointer when there is nothing that it could cover.
    pub fn toggle_shutter(&mut self, ui: &Ui, settings: &Settings) {
        let roi = self.rois.first_selected();
        let Some(content) = self.active_mut() else {
            return;
        };
        let Some(header) = content.file_header() else {
            self.rois.tell(ui, "The image has not been read yet.");
            return;
        };
        let shutters = &mut content.changes.shutter;
        if !shutters.toggle(roi.as_deref(), &header, settings.shutter) {
            self.rois.tell(ui, NONE);
        }
    }

    /// Tiles whose image is covered somewhere, from 0, and those of them where the user did it.
    pub fn covered(&self) -> [Vec<usize>; 2] {
        let first = |t: &super::Tile| t.content().and_then(|c| c.cells().first()?.covered_by());
        let cells: Vec<_> = self.tiles.iter().map(first).collect();
        [false, true].map(|hand| {
            let on = cells.iter().enumerate();
            let on = on.filter(|(_, c)| c.is_some_and(|by_hand| by_hand || !hand));
            on.map(|(tile, _)| tile).collect()
        })
    }

    pub(super) fn shutter_entries(&mut self, ui: &mut Ui, settings: &Settings) {
        let mut on = self.is_shutter_on(settings);
        if ui.checkbox(&mut on, "Shutter").clicked() {
            self.toggle_shutter(ui, settings);
        }
        let by_hand = |c: &Content| c.changes.shutter.hand.is_some();
        if self.active().is_some_and(by_hand)
            && ui.button("Remove the Shutter Set by Hand").clicked()
            && let Some(content) = self.active_mut()
        {
            content.forget_shutter();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use viewer_engine::{Shutter, ShutterShape};
    use viewer_roi::Point;

    fn image(width: u32, height: u32, shutter: bool) -> FrameHeader {
        let circle = ShutterShape::Circle {
            column: 5.0,
            row: 5.0,
            radius: 3.0,
        };
        FrameHeader {
            width,
            height,
            shutter: shutter.then(|| {
                Arc::new(Shutter {
                    shapes: vec![circle],
                    gray: 0,
                })
            }),
            ..FrameHeader::default()
        }
    }

    fn roi(a: [f64; 2], b: [f64; 2]) -> Roi {
        let [a, b] = [a, b].map(|[x, y]| Point::new(x, y));
        Roi::new(Shape::Rect { a, b })
    }

    fn free(covering: &Covering) -> [[f64; 2]; 2] {
        match covering.shutter.shapes[..] {
            [ShutterShape::Rectangle { columns, rows }] => [columns, rows],
            _ => panic!("no rectangle"),
        }
    }

    #[test]
    fn it_goes_around_an_roi_and_off_and_on_again() {
        let header = image(100, 50, false);
        let mut now = Shutters::default();
        assert!(!now.toggle(None, &header, true));
        assert_eq!(now, Shutters::default());
        // From any corner, and no further than the image.
        let first = roi([40.2, 30.0], [10.0, -7.0]);
        assert!(now.toggle(Some(&first), &header, true));
        let on = now.of(&header, false).unwrap();
        assert!(on.by_hand);
        assert_eq!(free(&on), [[10.0, 40.0], [0.0, 30.0]]);
        // The same ROI again switches it off, and then on.
        assert!(now.toggle(Some(&first), &header, true));
        assert_eq!(now.of(&header, true), None);
        assert!(now.toggle(None, &header, true));
        assert_eq!(now.of(&header, true), Some(on));
        // Another one is taken at once.
        assert!(now.toggle(Some(&roi([1.0, 2.0], [3.0, 4.0])), &header, true));
        let on = now.of(&header, true).unwrap();
        assert_eq!(free(&on), [[1.0, 3.0], [2.0, 4.0]]);
        // Images of another size keep theirs.
        assert_eq!(now.of(&image(100, 51, false), true), None);
        assert!(!now.of(&image(100, 51, true), true).unwrap().by_hand);
        // What lies beside the image covers nothing.
        assert!(!Shutters::default().toggle(Some(&roi([200.0, 0.0], [300.0, 9.0])), &header, true));
        // It is kept in the files of the program.
        let text = serde_json::to_string(&now).unwrap();
        assert_eq!(serde_json::from_str::<Shutters>(&text).unwrap(), now);
    }

    #[test]
    fn the_setting_is_for_those_of_files() {
        let header = image(10, 10, true);
        let mut now = Shutters::default();
        assert!(now.of(&header, true).is_some_and(|c| !c.by_hand));
        assert_eq!(now.of(&header, false), None);
        assert!(now.toggle(None, &header, false));
        assert!(now.of(&header, false).is_some());
        assert!(now.toggle(None, &header, true));
        assert_eq!(now.of(&header, true), None);
    }

    /// Every graphics card fills the same dots only when no edge goes through the middle of
    /// one. Here all middles are on edges of pixels.
    #[test]
    fn covers_end_between_two_dots() {
        use eframe::egui::{Shape, pos2};
        for rotation in [0.0, 0.4] {
            let header = image(20, 10, true);
            let covering = Shutters::of_file(&header, true).unwrap();
            let cover = covering.cover(&header).unwrap();
            let mut viewport = Viewport::new(1, [57.0, 33.0]);
            viewport.set_image(viewer_engine::ImageInfo {
                size: [20, 10],
                pixel_aspect: 1.0,
                window: None,
                function: viewer_types::VoiFunction::Linear,
                lut_range: None,
                range: None,
                usual: None,
                fractional: false,
            });
            viewport.apply(viewer_engine::Command::SetZoom(viewer_engine::Zoom::Scale(
                1.0,
            )));
            viewport.apply(viewer_engine::Command::SetRotation(rotation));
            let rect = Rect::from_min_size(pos2(8.0, 3.0), vec2(57.0, 33.0) / 1.5);
            let mut p = egui_kittest::Harness::builder()
                .with_pixels_per_point(1.5)
                .build_ui(move |ui| paint(ui, rect, &viewport, &cover, &mut Vec::new()));
            p.run();
            let corners = p.output().shapes.iter().filter_map(|s| match &s.shape {
                Shape::Mesh(mesh) => Some(mesh.vertices.iter().map(|v| v.pos)),
                _ => None,
            });
            let corners: Vec<_> = corners.flatten().collect();
            assert!(corners.len() >= 8 * 4, "{}", corners.len());
            for at in corners {
                let off = [at.x - 8.0, at.y - 3.0].map(|v| v * 1.5);
                let off = off.map(|v| (v - v.round()).abs());
                assert!(off.iter().all(|v| *v < 1e-3), "{at:?}");
            }
        }
    }
}
