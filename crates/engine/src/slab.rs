//! Several images of a series as one thicker image, from their values and not from what the
//! window makes of them.

use std::sync::Arc;

use viewer_types::{Pixels, PlaneGeometry};

use crate::source::{CancelToken, FrameHeader, LoadError, LoadedFrame};

/// Pixels between two looks at the [`CancelToken`], and between two images: a block of this
/// size stays in the fast memory of a processor.
const BLOCK: usize = 1 << 14;

/// What becomes of the values at one place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SlabKind {
    Mean,
    /// Maximum intensity projection.
    #[default]
    Max,
    /// Minimum intensity projection.
    Min,
}

impl SlabKind {
    pub const ALL: [Self; 3] = [Self::Mean, Self::Max, Self::Min];

    /// As on the image.
    pub fn name(self) -> &'static str {
        match self {
            Self::Mean => "Mean",
            Self::Max => "MIP",
            Self::Min => "MinIP",
        }
    }
}

/// What a thick image is made of. Shown with it all the time, see [`Self::text`].
#[derive(Clone, Debug, PartialEq)]
pub struct SlabFacts {
    pub kind: SlabKind,
    /// The images in it.
    pub images: usize,
    /// How many were asked for. The end of the series can leave fewer.
    pub wanted: usize,
    /// Distance between the middles of neighbours, mm. `None` with a single image.
    pub step: Option<f64>,
    /// From the outer face of the first image to that of the last one, mm. `None` when the
    /// files do not say how thick an image is.
    pub thickness: Option<f64>,
    /// Between neighbours that do not touch, mm: this part was not imaged.
    pub gap: Option<f64>,
    /// Degrees between the way through the images and their normal, as with a tilted gantry.
    pub slant: Option<f64>,
    /// The plane of the last image. Pixels keep the place that they have in the first one.
    pub last: Option<PlaneGeometry>,
}

impl SlabFacts {
    pub fn is_short(&self) -> bool {
        self.images < self.wanted
    }

    /// Kind, images and thickness in mm, and after a colon what else the reader has to know.
    pub fn text(&self) -> String {
        let count = if self.images == 1 { "image" } else { "images" };
        let mut text = format!("{} of {} {count}", self.kind.name(), self.images);
        let mut more = Vec::new();
        match (self.thickness, self.step) {
            (Some(mm), _) => text += &format!(", {mm:.2} mm"),
            (None, Some(step)) => {
                let mm = step * (self.images - 1) as f64;
                text += &format!(", {mm:.2} mm");
                more.push("between the outer middles, as the thickness is not known".into());
            }
            (None, None) => more.push("thickness not known".into()),
        }
        if self.is_short() {
            more.push(format!("the series ends, {} asked for", self.wanted));
        }
        if let Some(gap) = self.gap {
            more.push(format!("{gap:.2} mm between images not imaged"));
        }
        if let Some(degrees) = self.slant {
            more.push(format!("{degrees:.0}\u{b0} off the normal"));
        }
        if more.is_empty() {
            text
        } else {
            format!("{text}: {}", more.join(", "))
        }
    }

    /// Which images of the series are in it when it begins with this one, from 0, and how thick
    /// it is. `None` when the series has not so many.
    pub fn place(&self, first: usize, count: usize) -> Option<(String, String)> {
        let last = first + self.images;
        let images = match self.images {
            _ if last > count => return None,
            0 | 1 => format!("{}", first + 1),
            _ => format!("{}-{last}", first + 1),
        };
        let thickness = self.thickness.map(|mm| format!(" {mm:.2} mm"));
        let kind = self.kind.name();
        Some((images, format!("{kind}{}", thickness.unwrap_or_default())))
    }

    /// There is more to know than [`Self::place`] says.
    pub fn is_unusual(&self) -> bool {
        self.is_short() || self.gap.is_some() || self.slant.is_some() || self.thickness.is_none()
    }

    /// For behind a value.
    pub fn short_text(&self) -> String {
        format!("{} of {}", self.kind.name(), self.images)
    }
}

/// Makes one image of several. The first one gives everything but the values: place,
/// overlays, window and names. `facts` say what is told about the result, so the caller has
/// checked that the images belong together.
///
/// A place where one of the values is not a number has none. A mean is worked out with twice
/// the digits.
pub fn thick_image(
    frames: &[Arc<LoadedFrame>],
    facts: SlabFacts,
    cancel: &CancelToken,
) -> Result<LoadedFrame, LoadError> {
    let first = frames
        .first()
        .ok_or_else(|| LoadError::decode("the slab has no images"))?;
    let mut inputs: Vec<&[f32]> = Vec::with_capacity(frames.len());
    for loaded in frames {
        let (f, g) = (&loaded.frame, &first.frame);
        let Pixels::Gray(values) = &f.pixels else {
            return Err(LoadError::decode("Colour images have no thick slab."));
        };
        if [f.width, f.height] != [g.width, g.height] || f.inverted != g.inverted {
            return Err(LoadError::decode("The images of the slab differ."));
        }
        inputs.push(values);
    }
    let size = inputs[0].len();
    if inputs.iter().any(|v| v.len() != size) {
        return Err(LoadError::decode("The images of the slab differ in size."));
    }
    let mut out: Vec<f32> = Vec::new();
    out.try_reserve_exact(size)
        .map_err(|_| LoadError::decode("There is not enough free memory."))?;
    let mut sums = vec![0.0_f64; BLOCK];
    for start in (0..size).step_by(BLOCK) {
        cancel.check()?;
        let block = start..(start + BLOCK).min(size);
        let (base, others) = (&inputs[0][block.clone()], &inputs[1..]);
        match facts.kind {
            SlabKind::Mean => {
                let sums = &mut sums[..base.len()];
                for (s, v) in sums.iter_mut().zip(base) {
                    *s = f64::from(*v);
                }
                for other in others {
                    for (s, v) in sums.iter_mut().zip(&other[block.clone()]) {
                        *s += f64::from(*v);
                    }
                }
                let count = inputs.len() as f64;
                out.extend(sums.iter().map(|s| (s / count) as f32));
            }
            SlabKind::Max => extreme(&mut out, base, others, block, |a, b| a > b),
            SlabKind::Min => extreme(&mut out, base, others, block, |a, b| a < b),
        }
    }
    let mut frame = first.frame.clone();
    frame.pixels = Pixels::Gray(out.into());
    let old = &first.header;
    let same_factor = frames.iter().all(|f| f.header.suv_factor == old.suv_factor);
    let header = FrameHeader {
        slice_thickness: facts.thickness,
        suv_factor: old.suv_factor.filter(|_| same_factor),
        slab: Some(facts),
        by_hand: frames.iter().any(|f| f.header.by_hand),
        changed: frames.iter().any(|f| f.header.changed),
        ..FrameHeader::clone(old)
    };
    let mut loaded = LoadedFrame::new(frame, Arc::new(header));
    loaded.overlays.clone_from(&first.overlays);
    loaded.overlay_error.clone_from(&first.overlay_error);
    Ok(loaded)
}

fn extreme(
    out: &mut Vec<f32>,
    base: &[f32],
    others: &[&[f32]],
    block: std::ops::Range<usize>,
    better: impl Fn(f32, f32) -> bool,
) {
    let start = out.len();
    out.extend_from_slice(base);
    for other in others {
        for (now, v) in out[start..].iter_mut().zip(&other[block.clone()]) {
            // Once it is not a number, it stays so.
            if better(*v, *now) || v.is_nan() {
                *now = if now.is_nan() { *now } else { *v };
            }
        }
    }
}
