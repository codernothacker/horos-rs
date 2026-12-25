//! What the user has done to the values of an image: colours turned into grey values and back,
//! a mask taken off, a filter. The result carries [`Edits`] in its header, so that everything
//! that shows it can say so.

use std::sync::Arc;

use viewer_types::{Frame, Pixels, PlaneGeometry, Vec3, VoiFunction, Window};

use crate::filter::{Kernel, filtered};
use crate::source::{CancelToken, FrameHeader, LoadError, LoadedFrame};
use crate::subtract::{Gray, Subtraction, subtracted, subtraction_window};

/// Which of the colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Red,
    Green,
    Blue,
    /// All three, or their mean.
    All,
}

impl Channel {
    pub const ALL: [Self; 4] = [Self::Red, Self::Green, Self::Blue, Self::All];

    pub fn name(self) -> &'static str {
        match self {
            Self::Red => "Red",
            Self::Green => "Green",
            Self::Blue => "Blue",
            Self::All => "RGB",
        }
    }
}

/// Grey values as colours: the window is black at one end and full at the other.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tint {
    pub channel: Channel,
    pub window: Window,
}

/// A mask, and which image it is, from 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mask {
    pub image: usize,
    pub how: Subtraction,
}

/// In the order in which they are done. A thick slab is made after `gray` and before the
/// others.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edits {
    /// Colours to grey values.
    pub gray: Option<Channel>,
    pub mask: Option<Mask>,
    /// Grey values to colours.
    pub tint: Option<Tint>,
    pub filter: Option<Arc<Kernel>>,
    /// The image is shown at another place of the patient, mm.
    pub moved: Option<Vec3>,
    /// The VOI LUT of the file is not used.
    pub without_lut: bool,
    /// PET in the unit of the file and not in SUV.
    pub file_unit: bool,
}

impl Edits {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The pixels are not those of the file any more.
    pub fn changes_pixels(&self) -> bool {
        self.gray.is_some() || self.mask.is_some() || self.tint.is_some() || self.filter.is_some()
    }

    /// Without those that have no meaning for this image.
    pub fn for_image(&self, image: &LoadedFrame) -> Self {
        let color = matches!(image.frame.pixels, Pixels::Rgba8(_));
        let grey = !color || self.gray.is_some();
        Self {
            gray: self.gray.filter(|_| color),
            mask: self.mask.filter(|_| grey),
            tint: self.tint.filter(|_| grey),
            filter: self.filter.clone(),
            moved: self.moved.filter(|_| image.header.geometry.is_some()),
            without_lut: self.without_lut && image.frame.voi_lut.is_some(),
            file_unit: self.file_unit && !color && image.header.suv_factor.is_some(),
        }
    }

    /// What is written on the image all the time, a line for each.
    pub fn lines(&self) -> Vec<String> {
        let mut all = Vec::new();
        if let Some(channel) = self.gray {
            all.push(match channel {
                Channel::All => "Converted to BW: mean of red, green and blue".into(),
                one => format!("Converted to BW: {} only", one.name().to_lowercase()),
            });
        }
        if let Some(Mask { image, how }) = self.mask {
            let mut text = format!("Subtraction: less image {image}");
            if how.part < 1.0 {
                text += &format!(" at {:.0} %", how.part * 100.0);
            }
            if how.shift != [0.0; 2] {
                let [right, down] = how.shift;
                text += &format!(", mask moved {right:+.2} right, {down:+.2} down (pixels)");
            }
            all.push(text);
        }
        if let Some(tint) = self.tint {
            all.push(match tint.channel {
                Channel::All => "Converted to RGB".into(),
                one => format!("Converted to RGB: {} only", one.name().to_lowercase()),
            });
        }
        if let Some(filter) = &self.filter {
            all.push(format!("Filter: {}", filter.name));
        }
        if let Some([x, y, z]) = self.moved {
            all.push(format!(
                "Position moved by hand: X {x:+.2}, Y {y:+.2}, Z {z:+.2} mm"
            ));
        }
        if self.without_lut {
            all.push("The VOI LUT of the file is not used".into());
        }
        if self.file_unit {
            all.push("Not in SUV: the values of the file".into());
        }
        all
    }

    /// For the name of a series, which has little room.
    pub fn name(&self) -> String {
        let mut all = Vec::new();
        all.extend(self.gray.map(|_| "BW".to_owned()));
        all.extend(self.mask.map(|Mask { image, how }| {
            let mut text = format!("less image {image}");
            if how.shift != [0.0; 2] {
                text += &format!(" moved {:+} {:+}", how.shift[0], how.shift[1]);
            }
            text
        }));
        all.extend(self.tint.map(|_| "RGB".to_owned()));
        all.extend(self.filter.as_ref().map(|f| f.name.clone()));
        all.extend(self.moved.map(|_| "other place".to_owned()));
        all.join(", ")
    }

    /// For behind a value of the changed pixels. Empty when they are those of the file.
    pub fn short_text(&self) -> String {
        let mut all = Vec::new();
        if self.gray.is_some() {
            all.push("BW");
        }
        if self.mask.is_some() {
            all.push("subtracted");
        }
        if self.tint.is_some() {
            all.push("RGB");
        }
        if let Some(filter) = &self.filter {
            all.push(&filter.name);
        }
        all.join(", ")
    }
}

/// Moves a plane in the patient.
pub fn moved_plane(plane: &PlaneGeometry, by: Vec3) -> PlaneGeometry {
    PlaneGeometry {
        origin: std::array::from_fn(|i| plane.origin[i] + by[i]),
        ..*plane
    }
}

/// Colours as grey values, for before a slab is made of several images.
pub fn in_grey(image: &LoadedFrame, channel: Channel) -> LoadedFrame {
    let Pixels::Rgba8(colors) = &image.frame.pixels else {
        return image.clone();
    };
    let value = |p: &[u8; 4]| {
        let [r, g, b] = [p[0], p[1], p[2]].map(f32::from);
        match channel {
            Channel::Red => r,
            Channel::Green => g,
            Channel::Blue => b,
            Channel::All => (r + g + b) / 3.0,
        }
    };
    let frame = Frame {
        pixels: Pixels::Gray(colors.as_chunks::<4>().0.iter().map(value).collect()),
        default_window: Some(Window {
            center: 127.5,
            width: 255.0,
        }),
        voi_function: VoiFunction::LinearExact,
        voi_lut: None,
        inverted: false,
        ..image.frame.clone()
    };
    let header = FrameHeader {
        color: false,
        ..FrameHeader::clone(&image.header)
    };
    remade(image, frame, header)
}

/// Does everything after the slab. `image` is grey already if [`Edits::gray`] asks for it, and
/// `mask` is the image that is taken off, in the same unit. `edits` fit the image, see
/// [`Edits::for_image`].
pub fn edited(
    image: &LoadedFrame,
    mask: Option<&LoadedFrame>,
    edits: &Edits,
    cancel: &CancelToken,
) -> Result<LoadedFrame, LoadError> {
    let mut frame = image.frame.clone();
    let mut header = FrameHeader::clone(&image.header);
    if edits.file_unit {
        header.suv_factor = None;
    }
    if edits.without_lut {
        frame.voi_lut = None;
        if frame.voi_function == VoiFunction::Lut {
            frame.voi_function = VoiFunction::Linear;
        }
    }
    if let Some(by) = edits.moved {
        for plane in [&mut frame.geometry, &mut header.geometry] {
            *plane = plane.as_ref().map(|p| moved_plane(p, by));
        }
        if let Some(last) = header.slab.as_mut().and_then(|s| s.last.as_mut()) {
            *last = moved_plane(last, by);
        }
    }
    if let Some(Mask { how, .. }) = &edits.mask {
        let missing = || LoadError::decode("The mask cannot be read.");
        let mask = mask.ok_or_else(missing)?;
        // Its values are in every pixel of the result.
        header.changed |= mask.header.changed;
        let values = subtracted(grey(&frame)?, grey(&mask.frame)?, how, cancel)?;
        frame.default_window = subtraction_window(&values);
        frame.voi_function = VoiFunction::LinearExact;
        frame.voi_lut = None;
        frame.pixels = Pixels::Gray(values.into());
        // Those of the file are for the whole image.
        header.presets.clear();
    }
    if let Some(tint) = &edits.tint {
        frame.pixels = tinted(grey(&frame)?.values, tint, frame.inverted);
        frame.inverted = false;
        frame.default_window = None;
        frame.voi_function = VoiFunction::Linear;
        frame.voi_lut = None;
        header.color = true;
        header.presets.clear();
    }
    if let Some(kernel) = &edits.filter {
        frame.pixels = filtered(&frame, kernel, cancel)?;
    }
    header.edits = Some(Arc::new(edits.clone()));
    Ok(remade(image, frame, header))
}

fn remade(old: &LoadedFrame, frame: Frame, header: FrameHeader) -> LoadedFrame {
    let mut new = LoadedFrame::new(frame, Arc::new(header));
    new.overlays.clone_from(&old.overlays);
    new.overlay_error.clone_from(&old.overlay_error);
    new.film.clone_from(&old.film);
    new
}

fn grey(frame: &Frame) -> Result<Gray<'_>, LoadError> {
    match &frame.pixels {
        Pixels::Gray(values) => Ok(Gray {
            size: [frame.width, frame.height].map(|n| n as usize),
            values,
        }),
        Pixels::Rgba8(_) => Err(LoadError::decode("The image has colours.")),
    }
}

fn tinted(values: &[f32], tint: &Tint, inverted: bool) -> Pixels {
    let low = tint.window.center - tint.window.width / 2.0;
    let width = tint.window.width.max(f64::MIN_POSITIVE);
    let mut out = Vec::with_capacity(values.len() * 4);
    for v in values {
        let part = ((f64::from(*v) - low) / width).clamp(0.0, 1.0);
        let part = if inverted { 1.0 - part } else { part };
        // Not a number becomes black.
        let v = (part * 255.0).round() as u8;
        let on = |c: Channel| {
            if tint.channel == c || tint.channel == Channel::All {
                v
            } else {
                0
            }
        };
        let [r, g, b] = [Channel::Red, Channel::Green, Channel::Blue].map(on);
        out.extend_from_slice(&[r, g, b, 255]);
    }
    Pixels::Rgba8(out.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(pixels: Pixels, header: FrameHeader) -> LoadedFrame {
        let count = match &pixels {
            Pixels::Gray(v) => v.len(),
            Pixels::Rgba8(v) => v.len() / 4,
        };
        let frame = Frame {
            width: count as u32,
            height: 1,
            pixels,
            inverted: false,
            geometry: header.geometry,
            pixel_spacing: None,
            default_window: Some(Window {
                center: 50.0,
                width: 100.0,
            }),
            voi_function: VoiFunction::Linear,
            voi_lut: None,
        };
        LoadedFrame::new(frame, Arc::new(header))
    }

    fn values(image: &LoadedFrame) -> &[f32] {
        match &image.frame.pixels {
            Pixels::Gray(v) => v,
            Pixels::Rgba8(_) => panic!("colours"),
        }
    }

    #[test]
    fn colours_to_grey_and_back() {
        let colors = vec![30, 60, 120, 255, 255, 0, 1, 255];
        let color = FrameHeader {
            color: true,
            ..FrameHeader::default()
        };
        let image_in = image(Pixels::Rgba8(colors.into()), color);
        let of = |c| values(&in_grey(&image_in, c)).to_vec();
        assert_eq!(of(Channel::Red), [30.0, 255.0]);
        assert_eq!(of(Channel::Green), [60.0, 0.0]);
        assert_eq!(of(Channel::Blue), [120.0, 1.0]);
        assert_eq!(of(Channel::All)[0], 70.0);
        assert!((of(Channel::All)[1] - 256.0 / 3.0).abs() < 1e-4);
        assert!(!in_grey(&image_in, Channel::All).header.color);

        // 0 to 100 becomes 0 to 255.
        let grey = vec![-5.0, 0.0, 20.0, 100.0, 400.0, f32::NAN];
        let grey = image(Pixels::Gray(grey.into()), FrameHeader::default());
        let edits = Edits {
            tint: Some(Tint {
                channel: Channel::Green,
                window: Window {
                    center: 50.0,
                    width: 100.0,
                },
            }),
            ..Edits::default()
        };
        let made = edited(&grey, None, &edits, &CancelToken::default()).unwrap();
        let Pixels::Rgba8(made_pixels) = &made.frame.pixels else {
            panic!()
        };
        let green: Vec<u8> = made_pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[1])
            .collect();
        assert_eq!(green, [0, 0, 51, 255, 255, 0]);
        assert!(
            made_pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| [p[0], p[2], p[3]] == [0, 0, 255])
        );
        assert!(made.header.color && made.range.is_none());
        assert_eq!(edits.lines(), ["Converted to RGB: green only"]);
    }

    #[test]
    fn a_mask_is_taken_off_before_the_filter() {
        let frame = |v: [f32; 4]| image(Pixels::Gray(v.to_vec().into()), FrameHeader::default());
        let (a, mask) = (frame([10.0, 10.0, 4.0, 10.0]), frame([9.0, 9.0, 9.0, 9.0]));
        let edits = Edits {
            mask: Some(Mask {
                image: 2,
                how: Subtraction::default(),
            }),
            ..Edits::default()
        };
        let made = edited(&a, Some(&mask), &edits, &CancelToken::default()).unwrap();
        assert_eq!(values(&made), [1.0, 1.0, -5.0, 1.0]);
        assert_eq!(made.frame.default_window.unwrap().center, 1.0);
        let with_filter = Edits {
            filter: Some(Arc::new(Kernel {
                name: "Lowpass".into(),
                size: 3,
                normalization: 9,
                matrix: vec![1; 9],
            })),
            ..edits.clone()
        };
        let made = edited(&a, Some(&mask), &with_filter, &CancelToken::default()).unwrap();
        for (v, w) in values(&made).iter().zip([1.0, -1.0, -1.0, -1.0]) {
            assert!((v - w).abs() < 1e-5);
        }
        assert_eq!(made.header.edits.as_deref(), Some(&with_filter));
        assert_eq!(with_filter.short_text(), "subtracted, Lowpass");
        assert_eq!(
            with_filter.lines(),
            ["Subtraction: less image 2", "Filter: Lowpass"]
        );
        assert!(edited(&a, None, &edits, &CancelToken::default()).is_err());

        // Values that were set by hand stay known, whichever of the two images has them.
        let by_hand = |image: &LoadedFrame| {
            let mut image = image.clone();
            Arc::make_mut(&mut image.header).changed = true;
            image
        };
        let changed = |a: &LoadedFrame, mask: &LoadedFrame| {
            let made = edited(a, Some(mask), &edits, &CancelToken::default());
            made.unwrap().header.changed
        };
        assert!(!changed(&a, &mask));
        assert!(changed(&by_hand(&a), &mask));
        assert!(changed(&a, &by_hand(&mask)));
    }

    #[test]
    fn a_moved_image_and_a_pet_in_the_unit_of_its_file() {
        let plane = PlaneGeometry {
            origin: [1.0, 2.0, 3.0],
            row_dir: [1.0, 0.0, 0.0],
            col_dir: [0.0, 1.0, 0.0],
            col_spacing: 1.0,
            row_spacing: 1.0,
        };
        let header = FrameHeader {
            geometry: Some(plane),
            suv_factor: Some(0.001),
            ..FrameHeader::default()
        };
        let pet = image(Pixels::Gray(vec![5000.0].into()), header);
        let edits = Edits {
            moved: Some([0.5, 0.0, -4.0]),
            file_unit: true,
            without_lut: true,
            ..Edits::default()
        };
        let edits = edits.for_image(&pet);
        assert!(!edits.without_lut, "it has none");
        let made = edited(&pet, None, &edits, &CancelToken::default()).unwrap();
        assert_eq!(values(&made), values(&pet));
        assert_eq!(made.header.geometry.unwrap().origin, [1.5, 2.0, -1.0]);
        assert_eq!(made.header.suv_factor, None);
        assert_eq!(edits.lines().len(), 2);
        assert!(!edits.changes_pixels() && edits.short_text().is_empty());
        // Nothing of this has a meaning for colours.
        let color = image(Pixels::Rgba8(vec![0; 4].into()), FrameHeader::default());
        let all = Edits {
            mask: Some(Mask {
                image: 1,
                how: Subtraction::default(),
            }),
            ..edits
        };
        assert!(all.for_image(&color).is_empty());
    }
}
