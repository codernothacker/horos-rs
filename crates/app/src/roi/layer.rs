//! Layers: a part of an image as a picture that lies over it and can be moved, "Create Layer from
//! Selected ROI" in Horos.

use super::worker::Job;
use super::{Answer, Canvas, Rois};
use crate::theme;
use crate::viewer::{Shades, image_text};
use eframe::egui::epaint::{Mesh, Vertex};
use eframe::egui::{
    Align2, Color32, ColorImage, Context, Painter, Pos2, Rect, TextureFilter, TextureHandle,
    TextureOptions, Ui, pos2, vec2,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use viewer_engine::LoadedFrame;
use viewer_render::memory::Reservation;
use viewer_roi::{Layer, Picture, Roi, Shape};
use viewer_roi_tools::{Change, ImageKey, RoiId};

/// Beside every layer.
pub const WHAT: &str = "Layer: a copy of pixels, not the image itself";
/// On paper, where only its frame is.
pub const NOT_PRINTED: &str = "Layer, its picture is not printed";

/// Horos puts it beside the ROI, or nobody would see it.
const BESIDE: [f64; 2] = [10.0, -10.0];
/// Columns and rows of one texture. Adapters have a limit, and pictures can be longer.
const PART: usize = 1024;

/// What the pixels under an ROI look like now, with nothing outside of it.
pub fn made_of(roi: &Roi, frame: &LoadedFrame, shades: &Shades) -> Result<Roi, String> {
    let nothing = || "The ROI has no pixels on the image.".to_owned();
    let size = [frame.frame.width, frame.frame.height];
    let mask = roi.mask(size[0], size[1]).ok_or_else(nothing)?.cropped();
    let (left, top, width, height) = mask.bounds();
    if mask.count() == 0 {
        return Err(nothing());
    }
    let all = shades.draw(frame).ok_or("The image cannot be drawn.")?;
    let wide = size[0] as usize;
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for (row, inside) in (top as usize..).zip(mask.data().chunks(width.max(1) as usize)) {
        let from = (row * wide + left as usize) * 4;
        let pixels = all[from..][..inside.len() * 4].as_chunks::<4>().0;
        for (pixel, inside) in pixels.iter().zip(inside) {
            rgba.extend(if *inside == 0 { [0; 4] } else { *pixel });
        }
    }
    let picture = Picture::new(width, height, rgba).ok_or("The ROI is too large for a layer.")?;
    let layer = Shape::Layer(Layer::on_pixels(picture.into(), left, top));
    let mut made = Roi::new(layer.translated(BESIDE[0], BESIDE[1]));
    made.name = match roi.name.as_str() {
        "" => "Layer".into(),
        name => format!("{name} Layer"),
    };
    made.color = roi.color;
    Ok(made)
}

/// Whether [`made_of`] is for it. As in Horos, not for a line or a text.
fn has_pixels(shape: &Shape) -> bool {
    super::list::has_area(shape)
}

impl Rois {
    pub fn start_layer(&mut self, ui: &Ui) {
        if let Some(why) = self.refusal() {
            self.tell(ui, why);
            return;
        }
        self.finish_form();
        let wanted = self
            .selected_alone()
            .filter(|(_, roi)| has_pixels(&roi.shape));
        let Some((id, roi)) = wanted else {
            self.tell(ui, "Select one ROI with an area first.");
            return;
        };
        let key = self.document.image_of(id);
        let mut canvases = self.on_screen.iter().map(|c| &c.1);
        let canvas = canvases.find(|c| Some(c.key) == key);
        let Some((canvas, shades)) = canvas.and_then(|c| Some((c, c.shades.clone()?))) else {
            self.tell(ui, "Show the image of the ROI first.");
            return;
        };
        if canvas.frame.header.slab.is_some() {
            self.tell(ui, "Not on a thick slab: a layer is a copy of one image.");
            return;
        }
        let job = Job::Layer(canvas.key, roi, Arc::clone(&canvas.frame), shades);
        self.ask(job);
    }

    pub(super) fn layer_made(&mut self, image: ImageKey, made: Result<Roi, String>) {
        let roi = match (made, self.refusal()) {
            (Ok(roi), None) => roi,
            (Err(why), _) | (_, Some(why)) => {
                self.notes.push(format!("No layer was made. {why}"));
                return;
            }
        };
        match self.document.apply([Change::Add { image, roi }]) {
            Ok(applied) => {
                // It is moved with this tool.
                self.set_tool(Some(viewer_roi_tools::Tool::Select));
                self.editor.select(applied.added);
                if !applied.undoable {
                    let text = "The new layer is too large to be undone.";
                    self.notes.push(text.into());
                }
            }
            Err(why) => self.notes.push(format!("No layer was made: {why}")),
        }
    }
}

/// On the thread of the worker.
pub(super) fn answer(key: ImageKey, roi: &Roi, frame: &LoadedFrame, shades: &Shades) -> Answer {
    Answer::Layer(key, made_of(roi, frame, shades))
}

/// A part of a picture: its first column and row, and its size.
struct Part {
    at: [usize; 2],
    size: [usize; 2],
    texture: TextureHandle,
    /// egui makes the textures, so nobody else counts them.
    _memory: Reservation,
}

/// `None` when there is no room for it.
type Loaded = (Arc<Picture>, Option<Vec<Part>>);

/// The pictures on the graphics card.
#[derive(Default)]
pub struct Textures {
    of: HashMap<Option<RoiId>, Loaded>,
    drawn: HashSet<Option<RoiId>>,
}

impl Textures {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// After a frame: what was not shown gives its memory back.
    pub fn end_frame(&mut self) {
        let drawn = std::mem::take(&mut self.drawn);
        self.of.retain(|id, _| drawn.contains(id));
    }

    pub fn draw(
        &mut self,
        painter: &Painter,
        canvas: &Canvas,
        id: Option<RoiId>,
        layer: &Layer,
        opacity: f32,
    ) {
        let corners = layer.corners.map(|p| canvas.to_screen(p));
        let place = Rect::from_points(&corners);
        if !place.is_finite() || !place.intersects(painter.clip_rect()) {
            return;
        }
        self.drawn.insert(id);
        let kept = self.of.get(&id);
        if !kept.is_some_and(|k| Arc::ptr_eq(&k.0, &layer.picture)) {
            let parts = load(painter.ctx(), &layer.picture);
            let kept = (Arc::clone(&layer.picture), parts);
            self.of.insert(id, kept);
        }
        let Some((_, Some(parts))) = self.of.get(&id) else {
            let text = "Not enough graphics memory to show this layer";
            let at = place.center();
            image_text(painter, at, Align2::CENTER_CENTER, text, 12.0, theme::WARN);
            return;
        };
        let [wide, high] = layer.picture.size().map(|v| v as f32);
        let to = |x: usize, y: usize| -> Pos2 {
            let (u, v) = (x as f32 / wide, y as f32 / high);
            let [a, b, c, d] = corners;
            a.lerp(b, u).lerp(d.lerp(c, u), v)
        };
        for part in parts {
            let mut mesh = Mesh::with_texture(part.texture.id());
            let [[left, top], [w, h]] = [part.at, part.size];
            for (u, v) in [(0, 0), (1, 0), (1, 1), (0, 1)] {
                mesh.vertices.push(Vertex {
                    pos: to(left + u * w, top + v * h),
                    uv: pos2(u as f32, v as f32),
                    color: Color32::WHITE.gamma_multiply(opacity),
                });
            }
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            painter.add(mesh);
        }
        // Also when the values are hidden, nobody must take it for the image.
        if place.width() > 50.0 && place.height() > 24.0 {
            let at = corners[0] + vec2(4.0, 3.0);
            image_text(painter, at, Align2::LEFT_TOP, "Layer", 11.0, theme::WARN);
        }
    }
}

fn load(ctx: &Context, picture: &Picture) -> Option<Vec<Part>> {
    let [wide, high] = picture.size().map(|v| v as usize);
    let pixels = picture.rgba().as_chunks::<4>().0;
    let mut out = Vec::new();
    for top in (0..high).step_by(PART) {
        for left in (0..wide).step_by(PART) {
            let size = [(wide - left).min(PART), (high - top).min(PART)];
            let bytes = (size[0] * size[1] * 4) as u64;
            let memory = Reservation::new("a layer of an ROI", bytes).ok()?;
            let rows = pixels.chunks(wide).skip(top).take(size[1]);
            let rows = rows.flat_map(|row| &row[left..][..size[0]]);
            let color = |p: &[u8; 4]| Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3]);
            let image = ColorImage::new(size, rows.map(color).collect());
            let options = TextureOptions {
                magnification: TextureFilter::Nearest,
                minification: TextureFilter::Linear,
                ..TextureOptions::NEAREST
            };
            out.push(Part {
                at: [left, top],
                size,
                texture: ctx.load_texture("roi-layer", image, options),
                _memory: memory,
            });
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use viewer_roi::Point;

    #[test]
    fn a_long_picture_is_in_parts_and_counted() {
        let ctx = Context::default();
        let picture = Picture::new(2500, 3, vec![7; 2500 * 3 * 4]).unwrap();
        let parts = load(&ctx, &picture).unwrap();
        let places: Vec<_> = parts.iter().map(|p| (p.at, p.size)).collect();
        assert_eq!(
            places,
            [
                ([0, 0], [1024, 3]),
                ([1024, 0], [1024, 3]),
                ([2048, 0], [452, 3])
            ]
        );
        let bytes: u64 = parts.iter().map(|p| p._memory.bytes()).sum();
        assert_eq!(bytes, 2500 * 3 * 4);
    }

    #[test]
    fn a_layer_has_the_pixels_in_the_roi_and_nothing_else() {
        // 6 columns, 4 rows; the value is ten times the column plus the row.
        let values = (0..4).flat_map(|y| (0..6).map(move |x| (10 * x + y) as f32));
        let frame = viewer_types::Frame {
            width: 6,
            height: 4,
            pixels: viewer_types::Pixels::Gray(values.collect::<Vec<_>>().into()),
            inverted: false,
            geometry: None,
            pixel_spacing: None,
            default_window: None,
            voi_function: Default::default(),
            voi_lut: None,
        };
        let frame = LoadedFrame::new(frame, Arc::default());
        let shades = Shades {
            windowing: Some(viewer_engine::Windowing {
                window: viewer_types::Window {
                    center: 25.5,
                    width: 52.0,
                },
                function: Default::default(),
            }),
            invert: false,
            clut: Default::default(),
        };
        // A triangle that has the pixels (1, 1), (2, 1), (3, 1), (1, 2) and (2, 2) by its
        // centres: the lower right part is outside.
        let points = [(0.5, 0.5), (3.6, 0.5), (3.6, 1.2), (0.5, 3.4)];
        let points = points.map(|(x, y)| Point::new(x, y)).to_vec();
        let mut roi = Roi::new(Shape::ClosedPolygon(points));
        roi.smooth = Some(false);
        roi.name = "Cyst".into();
        let inside = roi.mask(6, 4).unwrap().cropped();
        let (left, top, wide, _) = inside.bounds();
        let made = made_of(&roi, &frame, &shades).unwrap();
        assert_eq!(made.name, "Cyst Layer");
        let Shape::Layer(layer) = &made.shape else {
            panic!()
        };
        // Edges of pixels, ten columns to the right and ten rows up.
        let corner = layer.corners[0];
        let wanted = [f64::from(left) + 9.5, f64::from(top) - 10.5];
        assert_eq!([corner.x, corner.y], wanted);
        let mut count = 0;
        for (i, pixel) in layer.picture.rgba().as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (i as i32 % wide as i32 + left, i as i32 / wide as i32 + top);
            if !inside.contains(x.into(), y.into()) {
                assert_eq!(*pixel, [0; 4]);
                continue;
            }
            count += 1;
            // PS3.3 C.11.2.1.2: ((v - (25.5 - 0.5)) / (52 - 1) + 0.5) * 255.
            let value = f64::from(10 * x + y);
            let gray = ((value - 25.0) / 51.0 + 0.5) * 255.0;
            let gray = gray.round().clamp(0.0, 255.0) as u8;
            assert_eq!(*pixel, [gray, gray, gray, 255], "{x} {y}");
        }
        assert_eq!(count, inside.count());
        assert!(count >= 5, "{count}");

        let far = Roi::new(Shape::Rect {
            a: Point::new(20.0, 20.0),
            b: Point::new(30.0, 30.0),
        });
        assert!(made_of(&far, &frame, &shades).is_err());
    }
}
