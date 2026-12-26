//! "Flatten Fused Image": a fusion as one image with colours, as it was on the screen.

use super::fusion::{Laid, Over, Slice, Wanted};
use super::gpu::{Above, Fused, display, table_name, without_gaps};
use super::tile::Content;
use crate::mpr::look::{CLUTS, Look};
use std::fmt;
use std::sync::Arc;
use viewer_engine::{
    Affine2, Clut as Table, Command, Cover, FrameHeader, ImageInfo, Joined, JoinedHow, LoadError,
    LoadedFrame, Viewport, WindowChoice, Windowing, color_table,
};
use viewer_library::SeriesId;
use viewer_mpr::Warning;
use viewer_render::{Clut, plane_pixel_map, reference};
use viewer_types::{Frame, Pixels, VoiFunction};

struct Parts {
    wanted: Wanted,
    look: Look,
    opacity: f32,
    shown: Shades,
    /// Of the other series.
    name: String,
    series: SeriesId,
}

/// How grey values are drawn.
#[derive(Clone, PartialEq)]
pub struct Shades {
    pub windowing: Option<Windowing>,
    pub invert: bool,
    pub clut: Table,
}

impl Shades {
    pub fn of(viewport: &Viewport) -> Self {
        let state = viewport.state();
        Self {
            windowing: viewport.windowing(),
            invert: state.invert,
            clut: state.clut.clone(),
        }
    }

    /// One pixel of the screen for each of the image.
    fn viewport(&self, size: [u32; 2], info: ImageInfo) -> Viewport {
        let mut viewport = Viewport::new(1, size.map(f64::from));
        viewport.set_image(ImageInfo {
            // Rows are not made higher here.
            pixel_aspect: 1.0,
            ..info
        });
        if let Some(windowing) = self.windowing {
            viewport.apply_unrecorded(Command::SetWindow(WindowChoice::Fixed(windowing)));
        }
        viewport.apply_unrecorded(Command::SetInvert(self.invert));
        viewport.apply_unrecorded(Command::SetClut(self.clut.clone()));
        viewport
    }

    /// Red, green, blue and 255 for every pixel of an image.
    pub fn draw(&self, image: &LoadedFrame) -> Option<Vec<u8>> {
        self.draw_covered(image, None)
    }

    /// The same below a shutter. The image can be a smaller one of the image that this is for.
    pub fn draw_covered(&self, image: &LoadedFrame, cover: Option<&Cover>) -> Option<Vec<u8>> {
        let frame = without_gaps(image);
        let size = [frame.width, frame.height];
        let viewport = self.viewport(size, ImageInfo::of(image));
        let table = table_name(&viewport).and_then(color_table);
        let table = table.map(|t| Clut(*t));
        let params = display(&viewport, &frame, table.as_ref(), None)?;
        let mut pixels = reference::render(&params, size).ok()?;
        if let Some(cover) = cover {
            let part = |i: usize| f64::from(cover.size()[i]) / f64::from(size[i]);
            let places = Affine2 {
                m: [[part(0), 0.0], [0.0, part(1)]],
                t: [-0.5; 2],
            };
            cover.draw(&mut pixels, size, &places);
        }
        Some(bytes(pixels))
    }
}

fn bytes(pixels: Vec<[f64; 3]>) -> Vec<u8> {
    let byte = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    let mut colors = Vec::with_capacity(pixels.len() * 4);
    for [r, g, b] in pixels {
        colors.extend_from_slice(&[byte(r), byte(g), byte(b), 255]);
    }
    colors
}

/// Windows, colours and opacity stay as they were when it was flattened.
#[derive(Clone)]
pub struct Flat(Arc<Parts>);

impl PartialEq for Flat {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for Flat {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Flat")
    }
}

impl Flat {
    /// `None` until the values of the series on top are there.
    pub fn of(content: &Content, over: &Over) -> Option<Self> {
        Some(Self(Arc::new(Parts {
            wanted: over.wanted()?,
            look: over.look.clone()?,
            opacity: over.opacity,
            shown: Shades::of(&content.viewport),
            name: over.name(),
            series: over.row.id,
        })))
    }

    /// The other series, and how it was moved.
    pub fn other(&self) -> (SeriesId, &Wanted) {
        (self.0.series, &self.0.wanted)
    }

    /// Lays the other series over the image, one pixel for each of the image. An image that the
    /// series does not reach keeps its own colours.
    pub fn over(&self, image: LoadedFrame) -> Result<LoadedFrame, LoadError> {
        let parts = &*self.0;
        let base = without_gaps(&image);
        let size = [base.width, base.height];
        let viewport = parts.shown.viewport(size, ImageInfo::of(&image));
        let table = table_name(&viewport).and_then(color_table);
        let table = table.map(|t| Clut(*t));
        let slice = Slice::new(&image.header, &parts.wanted);
        let on_top = slice.frame.as_ref().zip(slice.plane());
        let on_top = on_top.and_then(|(frame, plane)| {
            let opacity = parts.look.opacity(frame.inverted);
            let fused = Fused {
                map: plane_pixel_map(plane, frame.geometry.as_ref()?),
                look: parts.look.clone(),
                table: opacity,
                opacity: parts.opacity,
            };
            let clut = CLUTS[fused.look.clut].table(opacity);
            Some((frame, clut, fused))
        });
        let above = on_top
            .as_ref()
            .map(|(frame, clut, fused)| Above::Fused(*frame, clut, fused));
        let nothing = || LoadError::decode("The images cannot be flattened.");
        let params = display(&viewport, &base, table.as_ref(), above).ok_or_else(nothing)?;
        let pixels = reference::render(&params, size).map_err(LoadError::decode)?;
        let colors = bytes(pixels);
        let frame = Frame {
            pixels: Pixels::Rgba8(colors.into()),
            inverted: false,
            default_window: None,
            voi_function: VoiFunction::Linear,
            voi_lut: None,
            ..base
        };
        let warnings = parts.wanted.volume.warnings();
        let by_hand = warnings
            .iter()
            .any(|w| matches!(w, Warning::ChangedValues { .. }));
        let name = &parts.name;
        let why = match slice.laid() {
            Laid::Shown | Laid::Despite(_) => None,
            Laid::Refused(refusal) => Some(refusal.to_string()),
            Laid::Beyond => Some("it does not reach this image".into()),
            Laid::NoPlace => Some("the place of this image is not known".into()),
        };
        let mut words = match why {
            Some(why) => format!("Flattened: {name} is not in the pixels: {why}"),
            None => format!("Flattened: {name} is in the pixels"),
        };
        if let Some([x, y, z]) = parts.wanted.moved_by() {
            words += &format!("\n{name} moved by hand: X {x:+.2}, Y {y:+.2}, Z {z:+.2} mm");
        }
        if let Laid::Despite(refusal) = slice.laid() {
            words += &format!("\nFused by user choice: {refusal}");
        }
        let header = FrameHeader {
            color: true,
            joined: Some(Joined {
                how: JoinedHow::Flattened,
                words: words.into(),
            }),
            presets: Vec::new(),
            changed: image.header.changed || by_hand,
            ..FrameHeader::clone(&image.header)
        };
        let mut made = LoadedFrame::new(frame, Arc::new(header));
        made.overlays.clone_from(&image.overlays);
        Ok(made)
    }
}
