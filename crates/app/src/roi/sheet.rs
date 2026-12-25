//! The lines of very many ROIs as one picture. Adapters that are programs need a millisecond for
//! a few dozen small triangles, and thousands of outlines would stop the window. Here they cost
//! what their pixels cost, and the adapter gets one rectangle.

use eframe::egui::epaint::Mesh;
use eframe::egui::{
    Color32, ColorImage, Context, Painter, Pos2, Rect, TextureHandle, TextureOptions, pos2,
};

#[derive(PartialEq)]
struct Picture {
    size: [usize; 2],
    pixels: Vec<Color32>,
}

impl Picture {
    fn for_egui(&self) -> ColorImage {
        ColorImage::new(self.size, self.pixels.clone())
    }
}

/// What is drawn in this frame, in pixels of the screen.
pub struct Sheet {
    image: Picture,
    /// Left and top, in pixels.
    origin: Pos2,
    /// Pixels in a point.
    scale: f32,
}

/// On the graphics card. It is only sent again when it is another one.
pub struct Kept {
    image: Picture,
    texture: TextureHandle,
}

impl Sheet {
    /// `None` when there is no place to draw on.
    pub fn new(ctx: &Context, place: Rect) -> Option<Self> {
        let most = ctx.input(|i| i.max_texture_side);
        Self::with(ctx.pixels_per_point(), most, place)
    }

    fn with(scale: f32, most: usize, place: Rect) -> Option<Self> {
        if !place.is_finite() || !place.is_positive() {
            return None;
        }
        let [min, max] = [place.min, place.max].map(|p| (p.to_vec2() * scale).to_pos2());
        let origin = min.floor();
        let size = [max.x - origin.x, max.y - origin.y].map(|v| v.ceil() as usize);
        let fits = size.iter().all(|v| (1..=most).contains(v));
        fits.then(|| Self {
            image: Picture {
                size,
                pixels: vec![Color32::TRANSPARENT; size[0] * size[1]],
            },
            origin,
            scale,
        })
    }

    fn at(&self, p: Pos2) -> Pos2 {
        pos2(p.x * self.scale, p.y * self.scale) - self.origin.to_vec2()
    }

    /// First and last one after it of the pixels between two places.
    fn between(from: f32, to: f32, size: usize) -> std::ops::Range<usize> {
        // Also right for places far outside, and for none.
        let [from, to] = [from.floor(), to.ceil()].map(|v| v.clamp(0.0, size as f32) as usize);
        from..to.max(from)
    }

    /// With round ends and soft edges. One without length is a dot. Width in points.
    pub fn line(&mut self, [a, b]: [Pos2; 2], width: f32, color: Color32) {
        let [a, b] = [a, b].map(|p| self.at(p));
        if !(a.is_finite() && b.is_finite()) {
            return;
        }
        let radius = (width * self.scale / 2.0).max(0.5);
        let reach = radius + 0.5;
        let [wide, high] = self.image.size;
        let along = b - a;
        let length = along.length();
        let (left, right) = (a.x.min(b.x) - reach, a.x.max(b.x) + reach);
        for y in Self::between(a.y.min(b.y) - reach, a.y.max(b.y) + reach, high) {
            let middle = y as f32 + 0.5;
            // Only the part of the row that the line can cross.
            let (mut from, mut to) = (left, right);
            if along.y.abs() > 1e-3 {
                let x = a.x + (middle - a.y) * along.x / along.y;
                let half = reach * length / along.y.abs() + 1.0;
                (from, to) = (from.max(x - half), to.min(x + half));
            }
            let row = &mut self.image.pixels[y * wide..][..wide];
            for x in Self::between(from, to, wide) {
                let p = pos2(x as f32 + 0.5, middle) - a;
                let t = if length > 0.0 {
                    (p.dot(along) / (length * length)).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let cover = (reach - (p - along * t).length()).clamp(0.0, 1.0);
                if cover > 0.0 {
                    row[x] = over(color, cover, row[x]);
                }
            }
        }
    }

    pub fn rect(&mut self, rect: Rect, color: Color32) {
        let [min, max] = [rect.min, rect.max].map(|p| self.at(p).round());
        let [wide, high] = self.image.size;
        for y in Self::between(min.y, max.y, high) {
            for x in Self::between(min.x, max.x, wide) {
                let pixel = &mut self.image.pixels[y * wide + x];
                *pixel = over(color, 1.0, *pixel);
            }
        }
    }

    pub fn show(self, painter: &Painter, kept: &mut Option<Kept>) {
        let options = TextureOptions::LINEAR;
        match kept {
            Some(k) if k.image == self.image => {}
            Some(k) => {
                k.texture.set(self.image.for_egui(), options);
                k.image = self.image;
            }
            None => {
                let texture = painter
                    .ctx()
                    .load_texture("rois", self.image.for_egui(), options);
                let image = self.image;
                *kept = Some(Kept { image, texture });
            }
        }
        let Some(k) = kept else {
            return;
        };
        let min = (self.origin.to_vec2() / self.scale).to_pos2();
        let [wide, high] = k.image.size.map(|v| v as f32 / self.scale);
        let mut mesh = Mesh::with_texture(k.texture.id());
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let place = Rect::from_min_max(min, pos2(min.x + wide, min.y + high));
        mesh.add_rect_with_uv(place, uv, Color32::WHITE);
        painter.add(mesh);
    }
}

/// Both are multiplied with their alpha already.
fn over(color: Color32, cover: f32, below: Color32) -> Color32 {
    let cover = (cover * 255.0).round() as u32;
    let [r, g, b, a] = color.to_array().map(|v| (u32::from(v) * cover + 127) / 255);
    let rest = 255 - a;
    let mix = |v: u32, w: u8| (v + (u32::from(w) * rest + 127) / 255).min(255) as u8;
    let [r2, g2, b2, a2] = below.to_array();
    Color32::from_rgba_premultiplied(mix(r, r2), mix(g, g2), mix(b, b2), mix(a, a2))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(scale: f32) -> Sheet {
        let place = Rect::from_min_max(pos2(10.0, 20.0), pos2(50.0, 50.0));
        Sheet::with(scale, 4096, place).unwrap()
    }

    fn alpha(s: &Sheet) -> f32 {
        let all = s.image.pixels.iter().map(|p| f32::from(p.a()) / 255.0);
        all.sum()
    }

    #[test]
    fn lines_have_their_place_and_area() {
        for scale in [1.0, 1.5, 2.0] {
            for (a, b) in [
                (pos2(15.0, 30.0), pos2(40.0, 30.0)),
                (pos2(20.0, 25.0), pos2(20.0, 45.0)),
                (pos2(15.0, 25.0), pos2(43.0, 44.0)),
                (pos2(40.0, 25.0), pos2(16.0, 27.0)),
                (pos2(30.0, 30.0), pos2(30.0, 30.0)),
            ] {
                let mut s = sheet(scale);
                s.line([a, b], 3.0, Color32::WHITE);
                // A strip with half a circle at each end.
                let wanted =
                    (3.0 * (b - a).length() + 9.0 * std::f32::consts::PI / 4.0) * scale * scale;
                let found = alpha(&s);
                assert!(
                    (found / wanted - 1.0).abs() < 0.06,
                    "{scale} {found} {wanted}"
                );
                let [wide, _] = s.image.size;
                for end in [a, b, a + (b - a) * 0.5] {
                    let p = s.at(end);
                    let pixel = s.image.pixels[p.y as usize * wide + p.x as usize];
                    assert_eq!(pixel, Color32::WHITE, "{scale} {end:?}");
                }
            }
        }
    }

    #[test]
    fn what_is_outside_or_not_finite_does_no_harm() {
        let mut s = sheet(2.0);
        for far in [-1e30, -1e5, 1e5, 1e30, f32::NAN, f32::INFINITY] {
            s.line([pos2(far, far), pos2(far, 0.0)], 3.0, Color32::WHITE);
            s.rect(
                Rect::from_min_max(pos2(far, far), pos2(far, far)),
                Color32::WHITE,
            );
        }
        assert_eq!(alpha(&s), 0.0);
        // Through the picture, from far outside on both sides.
        s.line([pos2(-1e5, 35.0), pos2(1e5, 35.0)], 2.0, Color32::WHITE);
        assert!((alpha(&s) - 80.0 * 4.0).abs() < 1.0);
        let none = Rect::from_min_max(pos2(5.0, 5.0), pos2(5.0, 9.0));
        assert!(Sheet::with(1.0, 4096, none).is_none());
        assert!(Sheet::with(1.0, 4096, Rect::EVERYTHING).is_none());
        assert!(Sheet::with(2.0, 16, Rect::from_min_max(pos2(0.0, 0.0), pos2(9.0, 9.0))).is_none());
    }

    #[test]
    fn colours_lie_over_each_other() {
        let mut s = sheet(1.0);
        let place = Rect::from_min_max(pos2(12.0, 22.0), pos2(14.0, 24.0));
        s.rect(place, Color32::WHITE);
        assert_eq!(alpha(&s), 4.0);
        s.rect(place, Color32::from_black_alpha(128));
        let pixel = s.image.pixels[2 * 40 + 2];
        assert_eq!(pixel.a(), 255);
        assert!(pixel.r().abs_diff(127) <= 1, "{pixel:?}");
        s.rect(place, Color32::RED);
        assert_eq!(s.image.pixels[2 * 40 + 2], Color32::RED);
    }
}
