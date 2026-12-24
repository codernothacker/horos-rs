//! Image attributes, and what varies per frame.

use std::sync::Arc;

use viewer_types::{PlaneGeometry, Vec3, VoiFunction, VoiLut, Window, dot};

use crate::attrs::{self, Attr, Obj, items, need_uint, number, numbers, text, uint};
use crate::error::{DicomError, Result};
use crate::layout::SampleKind;
use crate::lut;
use crate::orientation::{self, ImageSides};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Photometric {
    Monochrome1,
    Monochrome2,
    Palette,
    Rgb,
    YbrFull,
    YbrFull422,
    /// YBR_ICT or YBR_RCT, which only exist inside JPEG 2000.
    YbrJpeg2000,
    /// Only in video, where the video decoder converts it.
    YbrPartial420,
}

impl Photometric {
    pub fn is_color(self) -> bool {
        !matches!(self, Self::Monochrome1 | Self::Monochrome2)
    }

    /// The defined term for (0028,0004), or `None` for [`Self::YbrJpeg2000`],
    /// which covers two terms.
    pub fn defined_term(self) -> Option<&'static str> {
        Some(match self {
            Self::Monochrome1 => "MONOCHROME1",
            Self::Monochrome2 => "MONOCHROME2",
            Self::Palette => "PALETTE COLOR",
            Self::Rgb => "RGB",
            Self::YbrFull => "YBR_FULL",
            Self::YbrFull422 => "YBR_FULL_422",
            Self::YbrPartial420 => "YBR_PARTIAL_420",
            Self::YbrJpeg2000 => return None,
        })
    }
}

/// How the pixels of every frame are stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageInfo {
    pub rows: u32,
    pub columns: u32,
    pub frames: u32,
    pub samples_per_pixel: u32,
    pub photometric: Photometric,
    pub planar: bool,
    pub bits_allocated: u32,
    pub bits_stored: u32,
    pub high_bit: u32,
    pub signed: bool,
}

impl ImageInfo {
    pub(crate) fn read(obj: &Obj, kind: SampleKind) -> Result<Self> {
        let rows = need_uint(obj, attrs::ROWS)?;
        let columns = need_uint(obj, attrs::COLUMNS)?;
        if rows == 0 || rows > 65_535 {
            return Err(attrs::ROWS.invalid(rows));
        }
        if columns == 0 || columns > 65_535 {
            return Err(attrs::COLUMNS.invalid(columns));
        }
        let samples_per_pixel = uint(obj, attrs::SAMPLES_PER_PIXEL)?.unwrap_or(1);
        let name = text(obj, attrs::PHOTOMETRIC).ok_or_else(|| attrs::PHOTOMETRIC.missing())?;
        let photometric = match name.as_str() {
            "MONOCHROME1" => Photometric::Monochrome1,
            "MONOCHROME2" => Photometric::Monochrome2,
            "PALETTE COLOR" => Photometric::Palette,
            "RGB" => Photometric::Rgb,
            "YBR_FULL" => Photometric::YbrFull,
            "YBR_FULL_422" => Photometric::YbrFull422,
            "YBR_PARTIAL_420" => Photometric::YbrPartial420,
            "YBR_ICT" | "YBR_RCT" => Photometric::YbrJpeg2000,
            _ => {
                return Err(DicomError::Unsupported(format!(
                    "photometric interpretation {name}"
                )));
            }
        };
        let expected = match photometric {
            Photometric::Monochrome1 | Photometric::Monochrome2 | Photometric::Palette => 1,
            _ => 3,
        };
        if samples_per_pixel != expected {
            return Err(attrs::SAMPLES_PER_PIXEL.invalid(format!("{samples_per_pixel} for {name}")));
        }
        let bits_allocated = need_uint(obj, attrs::BITS_ALLOCATED)?;
        let allowed: &[u32] = match kind {
            SampleKind::Integer => &[1, 8, 16, 32],
            SampleKind::Float32 => &[32],
            SampleKind::Float64 => &[64],
        };
        if !allowed.contains(&bits_allocated) {
            return Err(DicomError::Unsupported(format!(
                "{bits_allocated} bits allocated"
            )));
        }
        if kind != SampleKind::Integer && photometric.is_color() {
            return Err(DicomError::Unsupported("floating point colour".into()));
        }
        let (bits_stored, high_bit, signed) = if kind == SampleKind::Integer {
            let stored = uint(obj, attrs::BITS_STORED)?.unwrap_or(bits_allocated);
            if stored == 0 || stored > bits_allocated {
                return Err(attrs::BITS_STORED.invalid(stored));
            }
            let high = uint(obj, attrs::HIGH_BIT)?.unwrap_or(stored - 1);
            if high >= bits_allocated || high + 1 < stored {
                return Err(attrs::HIGH_BIT.invalid(high));
            }
            let signed = match uint(obj, attrs::PIXEL_REPRESENTATION)?.unwrap_or(0) {
                0 => false,
                1 => true,
                other => return Err(attrs::PIXEL_REPRESENTATION.invalid(other)),
            };
            (stored, high, signed)
        } else {
            (bits_allocated, bits_allocated - 1, true)
        };
        Ok(Self {
            rows,
            columns,
            frames: uint(obj, attrs::NUMBER_OF_FRAMES)?.unwrap_or(1).max(1),
            samples_per_pixel,
            photometric,
            planar: uint(obj, attrs::PLANAR_CONFIGURATION)?.unwrap_or(0) == 1,
            bits_allocated,
            bits_stored,
            high_bit,
            signed,
        })
    }

    pub fn pixels(&self) -> u64 {
        u64::from(self.rows) * u64::from(self.columns)
    }
}

/// Which attribute the in-plane pixel spacing came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpacingSource {
    PixelSpacing,
    /// Measured at the detector, so not corrected for magnification.
    ImagerPixelSpacing,
}

/// Distance between pixel centres in millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PixelSpacing {
    /// Between adjacent rows.
    pub row: f64,
    /// Between adjacent columns.
    pub column: f64,
    pub source: SpacingSource,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rescale {
    /// A stored slope of 0 is read as 1.
    pub slope: f64,
    pub intercept: f64,
    /// Rescale Type, such as `HU`.
    pub kind: Option<String>,
}

/// VOI LUT Function (0028,1056) as written in the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiLutFunction {
    /// [`VoiFunction::Lut`] when there is a usable VOI LUT but no window.
    Supported(VoiFunction),
    /// An unknown term. The frame then has no default window, so that the
    /// values are not shown as if the window were linear.
    Unsupported(String),
}

/// Why a frame has no position in patient space.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GeometryError {
    #[error("the image position is missing")]
    MissingPosition,
    #[error("the image orientation is missing")]
    MissingOrientation,
    #[error("the pixel spacing is missing or not positive")]
    MissingSpacing,
    #[error("the image orientation is not a pair of perpendicular unit vectors")]
    InvalidOrientation,
}

/// Attributes that apply to one frame, after functional groups are resolved.
#[derive(Clone, Debug)]
pub struct FrameInfo {
    pub index: u32,
    pub geometry: Result<PlaneGeometry, GeometryError>,
    /// Also without a position. None when nothing usable is known.
    pub sides: Option<ImageSides>,
    pub spacing: Option<PixelSpacing>,
    pub slice_thickness: Option<f64>,
    pub rescale: Rescale,
    /// First VOI window, to be used with `voi_function` only. Always `None`
    /// for colour images.
    pub window: Option<Window>,
    pub voi_function: VoiLutFunction,
    /// Every usable item of the VOI LUT Sequence. Only one can be applied at a
    /// time, and never together with a window. Empty for colour images.
    pub voi_luts: Vec<Arc<VoiLut>>,
    /// Why other items were dropped.
    pub voi_lut_errors: Vec<String>,
}

/// Where to look for a macro: per-frame groups, then shared groups, then the
/// top-level data set.
struct Scopes<'a> {
    frame: Option<&'a Obj>,
    shared: Option<&'a Obj>,
    root: &'a Obj,
}

impl<'a> Scopes<'a> {
    fn of(&self, sequence: Attr) -> impl Iterator<Item = &'a Obj> + use<'a> {
        let root = self.root;
        [self.frame, self.shared]
            .into_iter()
            .flatten()
            .filter_map(move |g| items(g, sequence).first())
            .chain(std::iter::once(root))
    }

    fn numbers(&self, sequence: Attr, a: Attr) -> Result<Option<Vec<f64>>> {
        for scope in self.of(sequence) {
            if let Some(v) = numbers(scope, a)? {
                return Ok(Some(v));
            }
        }
        Ok(None)
    }
}

impl FrameInfo {
    pub(crate) fn read(root: &Obj, index: u32, image: &ImageInfo) -> Result<Self> {
        let scopes = Scopes {
            frame: items(root, attrs::PER_FRAME_GROUPS).get(index as usize),
            shared: items(root, attrs::SHARED_GROUPS).first(),
            root,
        };
        let spacing = spacing(&scopes)?;
        let slice_thickness = scopes
            .numbers(attrs::PIXEL_MEASURES, attrs::SLICE_THICKNESS)?
            .map(|v| v[0]);
        let rescale = rescale(&scopes)?;
        let voi = if image.photometric.is_color() {
            Voi::default()
        } else {
            let has_modality_lut = !items(root, attrs::MODALITY_LUT).is_empty();
            voi(
                &scopes,
                !has_modality_lut && can_be_negative(image, &rescale),
            )
        };
        Ok(Self {
            index,
            geometry: geometry(&scopes, spacing)?,
            sides: sides(&scopes)?,
            spacing,
            slice_thickness,
            rescale,
            window: voi.window,
            voi_function: voi.function,
            voi_luts: voi.luts,
            voi_lut_errors: voi.errors,
        })
    }
}

fn spacing(scopes: &Scopes) -> Result<Option<PixelSpacing>> {
    for (a, source) in [
        (attrs::PIXEL_SPACING, SpacingSource::PixelSpacing),
        (
            attrs::IMAGER_PIXEL_SPACING,
            SpacingSource::ImagerPixelSpacing,
        ),
    ] {
        for scope in scopes.of(attrs::PIXEL_MEASURES) {
            if let Some([row, column]) = numbers(scope, a)?.as_deref()
                && *row > 0.0
                && *column > 0.0
            {
                // The same number in both, and no calibration: it was measured at the detector
                // (PS3.3 10.7.1.3).
                let calibrated = || attrs::text(scopes.root, attrs::PIXEL_SPACING_CALIBRATION);
                let same = |at: Vec<f64>| {
                    let same = |a: f64, b: f64| (a / b - 1.0).abs() < 1e-6;
                    matches!(at[..], [r, c] if same(r, *row) && same(c, *column))
                };
                let imager = numbers(scopes.root, attrs::IMAGER_PIXEL_SPACING);
                let source = match source {
                    SpacingSource::PixelSpacing
                        if calibrated().is_none() && imager.ok().flatten().is_some_and(same) =>
                    {
                        SpacingSource::ImagerPixelSpacing
                    }
                    other => other,
                };
                return Ok(Some(PixelSpacing {
                    row: *row,
                    column: *column,
                    source,
                }));
            }
        }
    }
    Ok(None)
}

fn geometry(
    scopes: &Scopes,
    spacing: Option<PixelSpacing>,
) -> Result<Result<PlaneGeometry, GeometryError>> {
    let position = scopes.numbers(attrs::PLANE_POSITION, attrs::IMAGE_POSITION)?;
    let orientation = scopes.numbers(attrs::PLANE_ORIENTATION, attrs::IMAGE_ORIENTATION)?;
    Ok(plane(position.as_deref(), orientation.as_deref(), spacing))
}

fn sides(scopes: &Scopes) -> Result<Option<ImageSides>> {
    let vectors = scopes.numbers(attrs::PLANE_ORIENTATION, attrs::IMAGE_ORIENTATION)?;
    if let Ok(vectors) = directions(vectors.as_deref()) {
        return Ok(Some(ImageSides::Vectors(vectors)));
    }
    let stated = scopes.of(orientation::ORIENTATION_IN_FRAME);
    Ok(orientation::letters(scopes.root, stated).map(ImageSides::Letters))
}

fn plane(
    position: Option<&[f64]>,
    orientation: Option<&[f64]>,
    spacing: Option<PixelSpacing>,
) -> Result<PlaneGeometry, GeometryError> {
    let Some(&[x, y, z]) = position else {
        return Err(GeometryError::MissingPosition);
    };
    if orientation.is_none_or(|o| o.len() != 6) {
        return Err(GeometryError::MissingOrientation);
    }
    let spacing = spacing.ok_or(GeometryError::MissingSpacing)?;
    let [row_dir, col_dir] = directions(orientation)?;
    Ok(PlaneGeometry {
        origin: [x, y, z],
        row_dir,
        col_dir,
        col_spacing: spacing.column,
        row_spacing: spacing.row,
    })
}

/// Unit vectors along the rows and the columns.
fn directions(orientation: Option<&[f64]>) -> Result<[Vec3; 2], GeometryError> {
    let Some(&[a, b, c, d, e, f]) = orientation else {
        return Err(GeometryError::MissingOrientation);
    };
    // Decimal strings are often rounded to three or four digits.
    let unit = |v: Vec3| {
        let length = dot(v, v).sqrt();
        ((length - 1.0).abs() < 0.01).then(|| v.map(|x| x / length))
    };
    let row_dir = unit([a, b, c]).ok_or(GeometryError::InvalidOrientation)?;
    let col_dir = unit([d, e, f]).ok_or(GeometryError::InvalidOrientation)?;
    if dot(row_dir, col_dir).abs() > 0.01 {
        return Err(GeometryError::InvalidOrientation);
    }
    Ok([row_dir, col_dir])
}

fn rescale(scopes: &Scopes) -> Result<Rescale> {
    for scope in scopes.of(attrs::PIXEL_VALUE_TRANSFORMATION) {
        let slope = number(scope, attrs::RESCALE_SLOPE)?;
        let intercept = number(scope, attrs::RESCALE_INTERCEPT)?;
        if slope.is_some() || intercept.is_some() {
            return Ok(Rescale {
                slope: slope.filter(|s| *s != 0.0).unwrap_or(1.0),
                intercept: intercept.unwrap_or(0.0),
                kind: text(scope, attrs::RESCALE_TYPE),
            });
        }
    }
    Ok(Rescale {
        slope: 1.0,
        intercept: 0.0,
        kind: None,
    })
}

/// PS3.3 C.11.2.1.1: the input of a VOI LUT is signed when the possible range
/// of the rescaled values includes negative ones. Without rescale that is the
/// Pixel Representation.
fn can_be_negative(image: &ImageInfo, rescale: &Rescale) -> bool {
    let values = 2f64.powi(image.bits_stored as i32);
    let (min, max) = if image.signed {
        (-values / 2.0, values / 2.0 - 1.0)
    } else {
        (0.0, values - 1.0)
    };
    [min, max]
        .iter()
        .any(|v| v * rescale.slope + rescale.intercept < 0.0)
}

struct Voi {
    window: Option<Window>,
    function: VoiLutFunction,
    luts: Vec<Arc<VoiLut>>,
    errors: Vec<String>,
}

impl Default for Voi {
    fn default() -> Self {
        Self {
            window: None,
            function: VoiLutFunction::Supported(VoiFunction::Linear),
            luts: Vec::new(),
            errors: Vec::new(),
        }
    }
}

/// Windows and tables come from the innermost scope that has a usable one. A
/// damaged one must not stop the image from being shown.
fn voi(scopes: &Scopes, signed: bool) -> Voi {
    let mut out = Voi::default();
    for scope in scopes.of(attrs::FRAME_VOI_LUT) {
        for item in items(scope, attrs::VOI_LUT) {
            match lut::voi_lut(item, signed) {
                Ok(lut) => out.luts.push(Arc::new(lut)),
                Err(e) => out.errors.push(e.to_string()),
            }
        }
        let has_window = if let (Ok(Some(center)), Ok(Some(width))) = (
            number(scope, attrs::WINDOW_CENTER),
            number(scope, attrs::WINDOW_WIDTH),
        ) {
            out.function = match text(scope, attrs::VOI_LUT_FUNCTION).as_deref() {
                None | Some("LINEAR") => VoiLutFunction::Supported(VoiFunction::Linear),
                Some("LINEAR_EXACT") => VoiLutFunction::Supported(VoiFunction::LinearExact),
                Some("SIGMOID") => VoiLutFunction::Supported(VoiFunction::Sigmoid),
                Some(other) => VoiLutFunction::Unsupported(other.to_owned()),
            };
            out.window = (width > 0.0).then_some(Window { center, width });
            true
        } else {
            false
        };
        let shown = out.window.is_some() && matches!(out.function, VoiLutFunction::Supported(_));
        if !shown && !out.luts.is_empty() {
            out.function = VoiLutFunction::Supported(VoiFunction::Lut);
            out.window = None;
        }
        if has_window || !out.luts.is_empty() {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plane_rejects_bad_orientation() {
        let spacing = Some(PixelSpacing {
            row: 1.0,
            column: 1.0,
            source: SpacingSource::PixelSpacing,
        });
        let p: &[f64] = &[0.0; 3];
        for bad in [
            [0.0; 6],
            [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            [2.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        ] {
            assert_eq!(
                plane(Some(p), Some(&bad), spacing),
                Err(GeometryError::InvalidOrientation)
            );
        }
        assert_eq!(
            plane(Some(p), Some(&[1.0, 0.0, 0.0, 0.0, 1.0, 0.0]), None),
            Err(GeometryError::MissingSpacing)
        );
    }
}
