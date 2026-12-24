//! Lines of text as coverage.

use epaint::text::{FontDefinitions, FontId, FontProvider, Fonts, LayoutJob, TextOptions};
use epaint::{Color32, FontColorTransferFunction};
use std::sync::Arc;

/// Dots per mm at which text is measured, whatever it is drawn on: where lines break and what
/// is left out must not depend on the resolution.
const MEASURE: f64 = 24.0;
const ATLAS: usize = 4096;

/// Coverage of one line of text, 0 to 255.
pub(crate) struct Mask {
    pub size: [usize; 2],
    pub coverage: Vec<u8>,
}

impl Mask {
    pub fn at(&self, x: i64, y: i64) -> u8 {
        let [w, h] = self.size;
        match (usize::try_from(x), usize::try_from(y)) {
            (Ok(x), Ok(y)) if x < w && y < h => self.coverage[y * w + x],
            _ => 0,
        }
    }

    /// Wider by `by` dots on each side.
    pub fn grown(&self, by: usize) -> Self {
        let [w, h] = self.size;
        let size = [w + 2 * by, h + 2 * by];
        let mut across = vec![0; size[0] * h];
        for y in 0..h {
            for x in 0..w {
                let v = self.coverage[y * w + x];
                if v > 0 {
                    for out in &mut across[y * size[0] + x..=y * size[0] + x + 2 * by] {
                        *out = v.max(*out);
                    }
                }
            }
        }
        let mut coverage = vec![0; size[0] * size[1]];
        for y in 0..h {
            let line = &across[y * size[0]..][..size[0]];
            for to in y..=y + 2 * by {
                let out = &mut coverage[to * size[0]..][..size[0]];
                for (out, v) in out.iter_mut().zip(line) {
                    *out = (*out).max(*v);
                }
            }
        }
        Self { size, coverage }
    }
}

/// Draws text with the fonts of the program. One is enough for all pages.
pub struct Typesetter {
    definitions: FontDefinitions,
    providers: Vec<Arc<dyn FontProvider>>,
    fonts: Fonts,
}

impl Default for Typesetter {
    fn default() -> Self {
        Self::new(FontDefinitions::default(), Vec::new())
    }
}

impl Typesetter {
    /// `providers` are asked for characters that no font of `definitions` has. What nobody has
    /// becomes a box.
    pub fn new(definitions: FontDefinitions, providers: Vec<Arc<dyn FontProvider>>) -> Self {
        let fonts = fonts(&definitions, &providers);
        Self {
            definitions,
            providers,
            fonts,
        }
    }

    /// Width in mm at a font size in mm.
    pub(crate) fn width(&mut self, text: &str, size: f64) -> f64 {
        f64::from(self.lay_out(text, size * MEASURE).rect.width()) / MEASURE
    }

    fn lay_out(&mut self, text: &str, dots: f64) -> epaint::Galley {
        if self.fonts.font_atlas_fill_ratio() > 0.6 {
            self.fonts = fonts(&self.definitions, &self.providers);
        }
        // Values from files can hold line breaks.
        let text = text.replace(char::is_control, " ");
        let font = FontId::proportional(dots.clamp(1.0, 600.0) as f32);
        let job = LayoutJob::simple_singleline(text, font, Color32::WHITE);
        self.fonts.layout_uncached(1.0, Arc::new(job))
    }

    /// A line whose font size is `dots`.
    pub(crate) fn mask(&mut self, text: &str, dots: f64) -> Mask {
        let galley = self.lay_out(text, dots);
        let size = galley.rect.size();
        // Some letters reach out of their line a little.
        let size = [size.x, size.y].map(|v| v.ceil().max(1.0) as usize + 1);
        let mut coverage = vec![0; size[0] * size[1]];
        let atlas = self.fonts.texture_atlas().image();
        for row in &galley.rows {
            for glyph in &row.glyphs {
                let uv = glyph.uv_rect;
                let at = row.pos + (glyph.pos + uv.offset).to_vec2() - galley.rect.min.to_vec2();
                let [left, top] = [at.x, at.y].map(|v| v.round() as i64);
                for v in uv.min[1]..uv.max[1] {
                    for u in uv.min[0]..uv.max[0] {
                        let x = left + i64::from(u - uv.min[0]);
                        let y = top + i64::from(v - uv.min[1]);
                        let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) else {
                            continue;
                        };
                        if x < size[0] && y < size[1] {
                            let out = &mut coverage[y * size[0] + x];
                            *out = (*out).max(atlas[(usize::from(u), usize::from(v))].a());
                        }
                    }
                }
            }
        }
        Mask { size, coverage }
    }
}

fn fonts(definitions: &FontDefinitions, providers: &[Arc<dyn FontProvider>]) -> Fonts {
    let options = TextOptions {
        max_texture_side: ATLAS,
        color_transfer_function: FontColorTransferFunction::Off,
        // Hinting makes the width depend on the resolution.
        font_hinting: false,
        subpixel_binning: true,
    };
    Fonts::new(options, definitions.clone()).with_font_providers(providers.to_vec())
}

/// The longest beginning that fits, with "…" when something is missing.
pub(crate) fn shorten(texts: &mut Typesetter, text: &str, size: f64, width: f64) -> String {
    if texts.width(text, size) <= width {
        return text.to_owned();
    }
    let mut short: Vec<char> = text.chars().collect();
    while short.pop().is_some() {
        let cut = format!("{}…", short.iter().collect::<String>().trim_end());
        if texts.width(&cut, size) <= width {
            return cut;
        }
    }
    String::new()
}
