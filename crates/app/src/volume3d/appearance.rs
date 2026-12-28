//! What a 3D picture looks like beside its curve: the light, the background, a slab, surfaces
//! at values, and a cube with the sides of the patient.

use super::curve::Light;
use super::draw::image_text;
use super::eye::plus;
use super::scene::{Mode, Panel, Scene};
use super::ui::{heading, small};
use crate::mpr::look::Look;
use crate::theme;
use crate::toolbar::floating::settle;
use eframe::egui::{
    self, Align2, Color32, ComboBox, DragValue, Painter, Pos2, Rect, RichText, Slider, Stroke, Ui,
    vec2,
};
use serde::{Deserialize, Serialize};
use viewer_engine::PixelUnit;
use viewer_mpr::SeriesVolume;
use viewer_render::{Camera, CropBox, Isosurface, MOST_SURFACES, Paint, ViewFrom};
use viewer_types::{Vec3, dot};

/// Only what lies between two planes that face the viewer. It turns with the picture.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Slab {
    pub on: bool,
    /// In mm.
    pub thickness: f64,
    /// From the middle of the volume to that of the slab, away from the viewer.
    pub depth: f64,
}

/// Where the values of the volume go to this one or above.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub on: bool,
    pub value: f64,
    pub color: [f32; 3],
    pub opacity: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Appearance {
    pub background: [f32; 3],
    pub cube: bool,
    /// Less grain, in volume rendering.
    #[serde(default)]
    pub smooth: bool,
    pub slab: Slab,
    pub surfaces: [Layer; MOST_SURFACES],
    /// Of the bodies too, but they are not saved.
    alone: bool,
}

const BACKGROUNDS: [(&str, [f32; 3]); 3] =
    [("Black", [0.0; 3]), ("Grey", [0.5; 3]), ("White", [1.0; 3])];

impl Appearance {
    pub fn of(volume: &SeriesVolume, look: &Look) -> Self {
        let layer = |value, color, opacity| Layer {
            on: false,
            value,
            color,
            opacity,
        };
        // Bone and skin, as in Horos.
        let [first, second] = match volume.unit() {
            PixelUnit::Hounsfield => [300.0, -500.0],
            _ => [0.0, -0.25].map(|part| look.window.center + part * look.window.width),
        };
        Self {
            background: [0.0; 3],
            cube: true,
            smooth: false,
            slab: Slab {
                on: false,
                thickness: 20.0,
                depth: 0.0,
            },
            surfaces: [
                layer(first, [1.0; 3], 1.0),
                layer(second, [1.0, 0.592, 0.608], 0.4),
            ],
            alone: false,
        }
    }

    pub fn save(self, alone: bool) -> Self {
        Self { alone, ..self }
    }

    pub fn is_alone(&self) -> bool {
        self.alone
    }

    /// For saved ones, which can be anything.
    pub fn is_usable(&self) -> bool {
        let fraction = |v: &f32| (0.0..=1.0).contains(v);
        let layer =
            |l: &Layer| l.value.is_finite() && l.color.iter().all(fraction) && fraction(&l.opacity);
        self.background.iter().all(fraction)
            && self.surfaces.iter().all(layer)
            && self.slab.thickness.is_finite()
            && self.slab.thickness > 0.0
            && self.slab.depth.is_finite()
    }
}

impl Slab {
    /// As a box that is wider than the volume, whose middle and largest radius these are.
    fn cut(&self, camera: &Camera, center: Vec3, radius: f64) -> Option<CropBox> {
        let [right, down, forward] = camera.axes().ok()?;
        let wide = 1.01 * radius;
        Some(CropBox {
            center: plus(center, self.depth, forward),
            half_axes: [
                right.map(|v| v * wide),
                down.map(|v| v * wide),
                forward.map(|v| v * self.thickness / 2.0),
            ],
        })
    }
}

impl Scene {
    /// There is one box for both, so the crop box is switched off. It keeps its place.
    pub fn set_slab(&mut self, on: bool) {
        self.appearance.slab.on = on;
        self.crop.on &= !on;
    }

    pub fn set_crop(&mut self, on: bool) {
        self.crop.on = on;
        self.appearance.slab.on &= !on;
    }

    /// An eye that is inside sees from where it is.
    pub(super) fn slab(&self) -> Option<&Slab> {
        let slab = &self.appearance.slab;
        (slab.on && self.endo.is_none()).then_some(slab)
    }

    pub(super) fn slab_box(&self) -> Option<CropBox> {
        self.slab_box_for(&self.camera())
    }

    pub(super) fn slab_box_for(&self, camera: &Camera) -> Option<CropBox> {
        let body = &self.body;
        self.slab()?.cut(camera, body.center, body.radius)
    }

    /// Why surfaces that are switched on are not in the picture.
    pub fn no_surfaces(&self) -> Option<&'static str> {
        if !self.appearance.surfaces.iter().any(|s| s.on) {
            None
        } else if self.mode != Mode::Volume {
            Some("Surfaces are seen in volume rendering only")
        } else if self.over.is_some() {
            Some("Surfaces are not seen with another series on top")
        } else {
            None
        }
    }

    /// Those that are seen, for the graphics device.
    pub(super) fn surfaces(&self) -> [Option<Isosurface>; MOST_SURFACES] {
        let shown = self.mode == Mode::Volume && self.over.is_none();
        self.appearance.surfaces.map(|s| {
            (shown && s.on && s.opacity > 0.0).then_some(Isosurface {
                value: s.value as f32,
                paint: Paint {
                    color: s.color,
                    opacity: s.opacity,
                },
            })
        })
    }

    /// White texts are hard to read on the background.
    pub(super) fn is_bright(&self) -> bool {
        let [r, g, b] = self.appearance.background;
        self.seen_mode() == Mode::Volume && 0.3 * r + 0.6 * g + 0.1 * b > 0.3
    }

    /// The picture is bright where the texts are.
    pub(super) fn needs_plates(&self) -> bool {
        self.is_bright() || self.endo.is_some()
    }

    /// Those of the picture on the screen: colour and value.
    pub(super) fn surface_lines(&self) -> Vec<(Color32, String)> {
        let within = match self.picture.shown() {
            Some(shown) => shown.wanted.within.as_ref().map(|w| w.surfaces),
            None => Some(self.surfaces()),
        };
        let unit = self.unit();
        let all = within.into_iter().flatten().flatten();
        all.map(|s| {
            let value = format!("{:.1}", f64::from(s.value) * unit.factor);
            let value = value.trim_end_matches(".0");
            let text = format!("Surface from {value} {}", unit.name);
            (color(s.paint.color), text.trim_end().to_owned())
        })
        .collect()
    }

    /// For the description of a file and the text beside a picture.
    pub(super) fn surfaces_text(&self) -> Option<String> {
        let lines = self.surface_lines();
        let all: Vec<String> = lines.into_iter().map(|l| l.1).collect();
        (!all.is_empty()).then(|| format!("{}.", all.join(", ")))
    }
}

fn color(c: [f32; 3]) -> Color32 {
    let [r, g, b] = c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    Color32::from_rgb(r, g, b)
}

/// The texts are bright, so on a bright background and on the wall of an organ each gets a dark
/// plate, which is below all of them: `at` is its place among what is drawn.
pub(super) fn plates(painter: &Painter, scene: &Scene, at: egui::layers::ShapeIdx, texts: &[Rect]) {
    if scene.needs_plates() {
        let dark = Color32::from_black_alpha(150);
        let plate = |r: &Rect| egui::Shape::rect_filled(r.expand(2.0), theme::RADIUS, dark);
        painter.set(at, egui::Shape::Vec(texts.iter().map(plate).collect()));
    }
}

// The cube

/// A side of the patient: its axis, whether it is the one of larger numbers, its letter, and
/// its colour in Horos.
const SIDES: [(ViewFrom, usize, bool, &str, [u8; 3]); 6] = [
    (ViewFrom::Left, 0, true, "L", [70, 110, 255]),
    (ViewFrom::Right, 0, false, "R", [70, 110, 255]),
    (ViewFrom::Posterior, 1, true, "P", [60, 200, 90]),
    (ViewFrom::Anterior, 1, false, "A", [60, 200, 90]),
    (ViewFrom::Head, 2, true, "H", [235, 80, 70]),
    (ViewFrom::Feet, 2, false, "F", [235, 80, 70]),
];

/// A side that is seen: its corners from the middle of the cube, to the right and down, with the
/// cube reaching from -1 to 1, and how much it faces the viewer.
struct Face {
    from: ViewFrom,
    letter: &'static str,
    color: [u8; 3],
    corners: [[f64; 2]; 4],
    facing: f64,
}

fn faces(camera: &Camera) -> Vec<Face> {
    let Ok([right, down, forward]) = camera.axes() else {
        return Vec::new();
    };
    let seen = SIDES
        .into_iter()
        .filter_map(|(from, axis, high, letter, color)| {
            let sign = if high { 1.0 } else { -1.0 };
            let facing = -sign * forward[axis];
            let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
            let corners = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]].map(|[u, v]| {
                let mut p = [0.0; 3];
                (p[axis], p[a], p[b]) = (sign, u, v);
                [dot(p, right), dot(p, down)]
            });
            (facing > 1e-3).then_some(Face {
                from,
                letter,
                color,
                corners,
                facing,
            })
        });
    seen.collect()
}

/// From corner to corner it is just as wide as its place.
fn on_cube(place: Rect, corners: &[[f64; 2]; 4]) -> Vec<Pos2> {
    let half = place.width() / 2.0 / 3f32.sqrt();
    let at = |[x, y]: &[f64; 2]| place.center() + vec2(*x as f32, *y as f32) * half;
    corners.iter().map(at).collect()
}

/// The side of the cube at a point of the window.
pub(super) fn side_at(scene: &Scene, at: Pos2) -> Option<ViewFrom> {
    let place = scene.cube_at.get()?;
    let faces = faces(&scene.seen());
    let mut faces = faces.into_iter();
    let face = faces.find(|face| {
        let corners = on_cube(place, &face.corners);
        // Within, when it is on the same side of all edges.
        let sides = (0..4).map(|i| {
            let (edge, to) = (corners[(i + 1) % 4] - corners[i], at - corners[i]);
            edge.x * to.y - edge.y * to.x
        });
        let sides: Vec<f32> = sides.collect();
        sides.iter().all(|s| *s > 0.0) || sides.iter().all(|s| *s < 0.0)
    });
    face.map(|face| face.from)
}

/// Turns as the volume does. Without certain sides there is none. It stands at the upper right,
/// as in Horos, below what is written there. Returns its place.
pub(super) fn cube(
    painter: &Painter,
    scene: &Scene,
    rect: Rect,
    taken: &mut Vec<Rect>,
) -> Option<Rect> {
    if !scene.appearance.cube || scene.volume.sides_unknown() {
        return None;
    }
    let side = (0.1 * rect.width().min(rect.height())).clamp(52.0, 96.0);
    let corner = rect.right_top() + vec2(-6.0 - side, 6.0);
    let place = Rect::from_min_size(corner, egui::Vec2::splat(side));
    let place = settle(place, rect, false, taken);
    taken.push(place);
    let half = place.width() / 2.0 / 3f32.sqrt();
    for face in faces(&scene.seen()) {
        let light = 0.45 + 0.55 * face.facing;
        let [r, g, b] = face.color.map(|c| (f64::from(c) * light) as u8);
        let corners = on_cube(place, &face.corners);
        let edge = Stroke::new(1.0, Color32::from_gray(40));
        let fill = Color32::from_rgb(r, g, b);
        let middle = Rect::from_points(&corners).center();
        painter.add(egui::Shape::convex_polygon(corners, fill, edge));
        // Nearly from its edge a letter would say nothing.
        if face.facing > 0.4 {
            let size = half * 1.1 * face.facing as f32;
            let white = Color32::WHITE;
            image_text(
                painter,
                middle,
                Align2::CENTER_CENTER,
                face.letter,
                size,
                white,
            );
        }
    }
    Some(place)
}

// The panel

pub fn show_panel(scene: &mut Scene) {
    scene.panel = match scene.panel {
        Some(Panel::Appearance) => None,
        _ => Some(Panel::Appearance),
    };
}

fn warn(ui: &mut Ui, text: &str) {
    let text = RichText::new(text).size(theme::SMALL).color(theme::WARN);
    ui.add(egui::Label::new(text).wrap());
}

/// Shows the bytes that are drawn.
pub(super) fn color_button(ui: &mut Ui, color: &mut [f32; 3]) -> egui::Response {
    let mut bytes = color.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
    let button = ui.color_edit_button_srgb(&mut bytes);
    if button.changed() {
        *color = bytes.map(|b| f32::from(b) / 255.0);
    }
    button
}

/// A name, and a slider that ends in its number.
fn line(ui: &mut Ui, name: &str, slider: Slider<'_>, hint: &str) {
    ui.horizontal(|ui| {
        const NAME: f32 = 62.0;
        const NUMBER: f32 = 58.0;
        let gaps = 2.0 * ui.spacing().item_spacing.x;
        let left = ui.available_width() - NAME - NUMBER - gaps;
        ui.spacing_mut().slider_width = left.clamp(40.0, 80.0);
        let size = vec2(NAME, ui.spacing().interact_size.y);
        let left = egui::Layout::left_to_right(egui::Align::Center);
        ui.allocate_ui_with_layout(size, left, |ui| {
            ui.set_min_width(size.x);
            ui.label(name);
        });
        ui.add(slider).on_hover_text(hint);
    });
}

pub fn panel(ui: &mut Ui, scene: &mut Scene) {
    slab(ui, scene);
    ui.separator();
    surfaces(ui, scene);
    ui.separator();
    shading(ui, scene);
    ui.separator();
    background(ui, scene);
    ui.separator();
    let hint = "A cube with the sides of the patient, which turns with the picture. A click on a side shows that side";
    ui.checkbox(&mut scene.appearance.cube, "Orientation cube")
        .on_hover_text(hint);
    if scene.appearance.cube && scene.volume.sides_unknown() {
        warn(
            ui,
            "It is not shown, because the sides of the patient are not known.",
        );
    }
}

fn slab(ui: &mut Ui, scene: &mut Scene) {
    heading(ui, "Slab");
    if scene.endo.is_some() {
        small(ui, "There is no slab in 3D Endoscopy.");
        return;
    }
    let mut on = scene.appearance.slab.on;
    let hint = "Shows only a part between two planes that face you. The crop box is off then";
    let toggle = ui.checkbox(&mut on, "Only a slab");
    if toggle.on_hover_text(hint).changed() {
        scene.set_slab(on);
    }
    if !on {
        return;
    }
    let far = scene.body.radius;
    let slab = &mut scene.appearance.slab;
    let thickness = Slider::new(&mut slab.thickness, 1.0..=(2.0 * far).max(2.0));
    let thickness = thickness.logarithmic(true).max_decimals(1).suffix(" mm");
    line(ui, "Thickness", thickness, "From its front to its back");
    let depth = Slider::new(&mut slab.depth, -far..=far);
    let hint = "From the middle of the volume: less is nearer to you";
    line(ui, "Depth", depth.max_decimals(1).suffix(" mm"), hint);
}

fn surfaces(ui: &mut Ui, scene: &mut Scene) {
    heading(ui, "Surfaces");
    let unit = scene.unit();
    let [min, max] = scene.volume.range().map(f64::from);
    let mut switched_on = false;
    for (i, layer) in scene.appearance.surfaces.iter_mut().enumerate() {
        let name = ["First surface", "Second surface"][i];
        ui.push_id(i, |ui| {
            switched_on |= ui.checkbox(&mut layer.on, name).changed() && layer.on;
            if !layer.on {
                return;
            }
            ui.horizontal(|ui| {
                ui.label("From");
                let mut value = layer.value * unit.factor;
                let field = DragValue::new(&mut value)
                    .speed((max - min) * unit.factor / 1000.0)
                    .range(min * unit.factor..=max * unit.factor)
                    .clamp_existing_to_range(false)
                    .max_decimals(2);
                let field = ui.add(field);
                if field.on_hover_text("Pixel value of the surface").changed() {
                    layer.value = value / unit.factor;
                }
                ui.label(RichText::new(&unit.name).color(theme::DIM));
                color_button(ui, &mut layer.color);
            });
            let mut percent = layer.opacity * 100.0;
            let slider = Slider::new(&mut percent, 5.0..=100.0).fixed_decimals(0);
            let hint = "How much it hides of what is behind it";
            line(ui, "Opacity", slider.suffix(" %"), hint);
            layer.opacity = percent / 100.0;
        });
    }
    if switched_on {
        scene.mode = Mode::Volume;
    }
    if scene.appearance.surfaces.iter().any(|s| s.on) {
        ui.checkbox(&mut scene.bodies.alone, "Without the volume around them")
            .on_hover_text("Only surfaces and ROI volumes are in the picture");
        if let Some(why) = scene.no_surfaces() {
            warn(ui, &format!("{why}."));
        }
        small(
            ui,
            "Where a surface lies depends on its value. It is no measurement.",
        );
    }
}

fn shading(ui: &mut Ui, scene: &mut Scene) {
    heading(ui, "Shading");
    let curve = &mut scene.curve;
    ui.checkbox(&mut curve.shading, "Light on the volume")
        .on_hover_text("Surfaces and ROI volumes always have light");
    let known = Light::PRESETS.iter().find(|p| p.1 == curve.light);
    ComboBox::from_id_salt("shading")
        .selected_text(known.map_or("Own values", |p| p.0))
        .width(150.0)
        .show_ui(ui, |ui| {
            for (name, light) in Light::PRESETS {
                ui.selectable_value(&mut curve.light, light, name);
            }
        });
    let hint = "Less grain, but small structures can be missing. For volume rendering only";
    ui.checkbox(&mut scene.appearance.smooth, "Smooth")
        .on_hover_text(hint);
    let light = &mut curve.light;
    let [ambient, diffuse, specular, power] = Light::RANGES;
    for (name, value, range, hint) in [
        (
            "Ambient",
            &mut light.ambient,
            ambient,
            "Seen in any position",
        ),
        (
            "Diffuse",
            &mut light.diffuse,
            diffuse,
            "The more a surface faces you",
        ),
        ("Specular", &mut light.specular, specular, "White gloss"),
        (
            "Power",
            &mut light.power,
            power,
            "Larger makes the gloss smaller",
        ),
    ] {
        line(ui, name, Slider::new(value, range).max_decimals(2), hint);
    }
    small(
        ui,
        "A preset of your own in 3D Presets keeps these values too.",
    );
}

fn background(ui: &mut Ui, scene: &mut Scene) {
    heading(ui, "Background");
    let volume = scene.mode == Mode::Volume;
    let own = &mut scene.appearance.background;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        ui.spacing_mut().button_padding.x = 6.0;
        for (name, color) in BACKGROUNDS {
            if ui.selectable_label(*own == color, name).clicked() {
                *own = color;
            }
        }
        color_button(ui, own).on_hover_text("Color behind the volume");
    });
    if !volume && *own != [0.0; 3] {
        small(ui, "Seen in volume rendering only.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::volume3d::eye::{Body, Eye};
    use viewer_render::VolumeShape;
    use viewer_types::PlaneGeometry;

    fn body() -> Body {
        Body::of(&CropBox::whole(&VolumeShape {
            dims: [100, 80, 50],
            first_slice: PlaneGeometry {
                origin: [-49.5, -39.5, 0.5],
                row_dir: [1.0, 0.0, 0.0],
                col_dir: [0.0, 1.0, 0.0],
                col_spacing: 1.0,
                row_spacing: 1.0,
            },
            slice_step: [0.0, 0.0, 1.0],
        }))
    }

    fn camera(from: ViewFrom) -> Camera {
        let body = body();
        let mut eye = Eye::new(&body);
        eye.look_from(from, &body);
        eye.camera(&body, [400, 300])
    }

    /// From the front, a depth of 10 mm is towards the back, and from the left towards the right.
    #[test]
    fn a_slab_faces_the_viewer() {
        let slab = Slab {
            on: true,
            thickness: 6.0,
            depth: 10.0,
        };
        let body = body();
        for (from, middle, across) in [
            (ViewFrom::Anterior, [0.0, 10.0, 25.0], [0.0, 1.0, 0.0]),
            (ViewFrom::Left, [-10.0, 0.0, 25.0], [1.0, 0.0, 0.0]),
        ] {
            let cut = slab.cut(&camera(from), body.center, body.radius).unwrap();
            for i in 0..3 {
                assert!((cut.center[i] - middle[i]).abs() < 1e-9, "{cut:?}");
                let thick = cut.half_axes[2][i].abs();
                assert!((thick - 3.0 * across[i]).abs() < 1e-9, "{cut:?}");
            }
            // Wider than the volume from corner to corner.
            let wide = cut.half_axes[0].map(|v| v * v).iter().sum::<f64>().sqrt();
            assert!(wide > (50f64.powi(2) + 40f64.powi(2) + 25f64.powi(2)).sqrt());
        }
    }

    /// The side that is looked at, whole and with its letter; from an oblique place three.
    #[test]
    fn the_cube_shows_the_sides_that_are_seen() {
        for (from, letter) in [
            (ViewFrom::Anterior, "A"),
            (ViewFrom::Posterior, "P"),
            (ViewFrom::Left, "L"),
            (ViewFrom::Right, "R"),
            (ViewFrom::Head, "H"),
            (ViewFrom::Feet, "F"),
        ] {
            let seen = faces(&camera(from));
            assert_eq!(seen.len(), 1);
            assert_eq!(seen[0].letter, letter);
            for corner in seen[0].corners {
                assert!(corner.iter().all(|c| (c.abs() - 1.0).abs() < 1e-9));
            }
        }
        // From the front, with the left side turned to the viewer, and a little from above.
        let turned = Camera {
            direction: [-0.6, 0.64, -0.48],
            ..camera(ViewFrom::Anterior)
        };
        let seen = faces(&turned);
        let letters: Vec<_> = seen.iter().map(|f| f.letter).collect();
        assert_eq!(letters, ["L", "A", "H"]);
        let middle = |i: usize, k: usize| seen[i].corners.iter().map(|c| c[k]).sum::<f64>() / 4.0;
        // L is right of A, and H above both.
        assert!(middle(0, 0) > 0.5 && middle(1, 0) < -0.3);
        assert!(middle(2, 1) < -0.5);
    }
}
