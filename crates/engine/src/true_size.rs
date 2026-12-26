//! Images in the size of the patient on a monitor: when the size of its pixels can be believed,
//! and for which images there is such a size.

use crate::source::FrameHeader;

/// How a monitor is connected, as far as it matters here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cable {
    /// Built in, or with a cable.
    Direct,
    /// A receiver without a cable, or a screen that a program made up.
    Indirect,
    /// A projector or glasses for the eyes, for example.
    Special,
}

/// What a monitor says about itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reported {
    /// Width and height.
    pub mm: [f64; 2],
    /// Of the panel.
    pub native: [u32; 2],
    pub cable: Cable,
    /// Monitors that show the same picture.
    pub copies: u32,
}

/// Why nobody can tell from the monitor how large its pixels are. For the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MonitorDoubt {
    #[error("The monitor does not say how large it is.")]
    Silent,
    #[error("The size of a projector or a wireless or virtual screen is not known.")]
    NoPanel,
    #[error("Several monitors show the same picture, and can be of different size.")]
    Copies,
    #[error("The size that the monitor reports cannot be right.")]
    Implausible,
    #[error("The monitor does not run at its own resolution, so its pixels are not known.")]
    OtherResolution,
}

/// Why a measurement with a ruler cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RulerDoubt {
    #[error("Type both lengths in millimetres.")]
    Missing,
    #[error("No monitor has pixels of this size. Is the length in millimetres?")]
    Implausible,
    #[error(
        "Width and height differ by more than 1.5 %. Measure again. If they really differ, the \
         monitor stretches the picture, and no image has its true size there."
    )]
    Stretched,
}

/// Why an image has no true size. For the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NoTrueSize {
    #[error("The file does not say how large the pixels of this image are.")]
    NoPixelSize,
    #[error(
        "This is a projection. Its pixel size is that at the detector, and the patient is \
         enlarged by an unknown factor."
    )]
    AtDetector,
}

/// Millimetres of the smallest and the largest pixels that monitors have.
const PIXELS: [f64; 2] = [0.04, 1.0];
/// Millimetres of the diagonal, from a small tablet to a television.
const DIAGONAL: [f64; 2] = [150.0, 3000.0];
/// How much two shapes may differ. Reports are in whole centimetres at times.
const SHAPE: f64 = 0.03;
/// How much two lengths of the ruler may differ.
const RULER: f64 = 0.015;
/// Shapes that some monitors and adapters write into the place of the size, in millimetres.
const SHAPES: [[f64; 2]; 6] = [
    [160.0, 90.0],
    [160.0, 100.0],
    [160.0, 120.0],
    [40.0, 30.0],
    [1600.0, 900.0],
    [1600.0, 1000.0],
];

fn differs(a: f64, b: f64, by: f64) -> bool {
    // Also when one of them is no number.
    !(1.0 - by..=1.0 + by).contains(&(a / b))
}

/// Millimetres of one pixel of the picture, which has `pixels` of them across and down.
pub fn pixel_of_monitor(
    reported: Option<&Reported>,
    pixels: [u32; 2],
) -> Result<f64, MonitorDoubt> {
    let r = reported.ok_or(MonitorDoubt::Silent)?;
    if r.cable != Cable::Direct {
        return Err(MonitorDoubt::NoPanel);
    }
    if r.copies > 1 {
        return Err(MonitorDoubt::Copies);
    }
    if !r.mm.iter().all(|v| v.is_finite() && *v > 0.0) {
        return Err(MonitorDoubt::Silent);
    }
    let shape = |v: [f64; 2]| v[0].max(v[1]) / v[0].min(v[1]);
    let diagonal = r.mm[0].hypot(r.mm[1]);
    let made_up = SHAPES
        .iter()
        .any(|s| r.mm.iter().zip(s).all(|(a, b)| (a - b).abs() < 0.6));
    let native = r.native.map(f64::from);
    if made_up
        || !(DIAGONAL[0]..=DIAGONAL[1]).contains(&diagonal)
        || r.native.contains(&0)
        || differs(shape(r.mm), shape(native), SHAPE)
    {
        return Err(MonitorDoubt::Implausible);
    }
    // Fewer pixels can fill the monitor or stand in a frame. On its side it still reports itself
    // lying.
    let [wide, high] = r.native;
    if pixels != [wide, high] && pixels != [high, wide] {
        return Err(MonitorDoubt::OtherResolution);
    }
    let long = |v: [f64; 2]| v[0].max(v[1]);
    let pixel = long(r.mm) / long(native);
    if !(PIXELS[0]..=PIXELS[1]).contains(&pixel) {
        return Err(MonitorDoubt::Implausible);
    }
    Ok(pixel)
}

/// The same from a square on the screen, whose width and height were measured with a ruler.
pub fn pixel_by_ruler(side: f64, mm: [f64; 2]) -> Result<f64, RulerDoubt> {
    if !mm.iter().all(|v| v.is_finite() && *v > 0.0) || side <= 0.0 {
        return Err(RulerDoubt::Missing);
    }
    if differs(mm[0], mm[1], RULER) {
        return Err(RulerDoubt::Stretched);
    }
    let pixel = (mm[0] + mm[1]) / 2.0 / side;
    if !(PIXELS[0]..=PIXELS[1]).contains(&pixel) {
        return Err(RulerDoubt::Implausible);
    }
    Ok(pixel)
}

/// Screen pixels for one column of an image, for [`crate::Zoom::Scale`]. `pixel` is the size of
/// a screen pixel in millimetres.
pub fn true_scale(header: &FrameHeader, pixel: f64) -> Result<f64, NoTrueSize> {
    let [column, row] = header.pixel_spacing.ok_or(NoTrueSize::NoPixelSize)?;
    if header.spacing_at_detector {
        return Err(NoTrueSize::AtDetector);
    }
    let good = |v: f64| v.is_finite() && v > 0.0;
    if !good(column) || !good(row) || !good(pixel) {
        return Err(NoTrueSize::NoPixelSize);
    }
    Ok(column / pixel)
}
