//! US Region Calibration (PS3.3 C.8.5.5).
//!
//! An ultrasound image can hold several regions with different scales, such as
//! a B-mode picture above a Doppler trace, or two pictures side by side. So
//! the calibration belongs to a region and is never turned into the pixel
//! spacing of the frame. Horos does that: the last centimetre region with
//! deltas replaces the spacing of the whole image, which gives wrong lengths
//! in every region with another scale and gives millimetres to pixels that lie
//! in no region at all.

use crate::attrs::{Attr, Obj, items, number, uint};
use dicom_core::Tag;

const REGIONS: Attr = Attr(Tag(0x0018, 0x6011), "SequenceOfUltrasoundRegions");

/// Region Spatial Format (0018,6012).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UsSpatialFormat {
    /// Absent, "none or not applicable" or a value the standard does not list.
    Unknown,
    /// An ordinary picture, of tissue or flow.
    TwoD,
    MMode,
    Spectral,
    Waveform,
    Graphics,
}

/// Physical Units X and Y Direction (0018,6024), (0018,6026).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UsUnit {
    /// Absent, "none or not applicable" or a value the standard does not list.
    Unknown,
    Percent,
    Decibel,
    Centimetre,
    Second,
    Hertz,
    DecibelPerSecond,
    CentimetrePerSecond,
    SquareCentimetre,
    SquareCentimetrePerSecond,
    CubicCentimetre,
    CubicCentimetrePerSecond,
    Degree,
}

/// Pixels covered by a region, first and last included, as written in the
/// file. They can lie outside the image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsBounds {
    pub min_column: u32,
    pub min_row: u32,
    pub max_column: u32,
    pub max_row: u32,
}

/// One item of (0018,6011). Attributes that are absent or unreadable are
/// `None`. Pairs are `[x, y]`: along a row, then along a column.
#[derive(Clone, Debug, PartialEq)]
pub struct UsRegion {
    pub bounds: Option<UsBounds>,
    pub spatial_format: UsSpatialFormat,
    /// Region Data Type (0018,6014), numbered as in PS3.3 C.8.5.5.1.2.
    pub data_type: Option<u32>,
    /// Region Flags (0018,6016), PS3.3 C.8.5.5.1.3.
    pub flags: Option<u32>,
    pub units: [UsUnit; 2],
    /// Physical change from one pixel to the next, in `units`. Can be negative.
    pub deltas: [Option<f64>; 2],
    /// Offset of the reference pixel from the first pixel of the region. It
    /// can lie outside the region.
    pub reference_pixel: Option<[i32; 2]>,
    /// Physical values at the reference pixel, in `units`.
    pub reference_values: [Option<f64>; 2],
}

impl UsRegion {
    pub(crate) fn read_all(root: &Obj) -> Vec<Self> {
        items(root, REGIONS).iter().map(Self::read).collect()
    }

    fn read(item: &Obj) -> Self {
        let attr = |element, name| Attr(Tag(0x0018, element), name);
        let whole = |element, name| uint(item, attr(element, name)).ok().flatten();
        let real = |element, name| number(item, attr(element, name)).ok().flatten();
        let offset = |element, name| {
            real(element, name)
                .filter(|v| v.fract() == 0.0 && v.abs() <= f64::from(i32::MAX))
                .map(|v| v as i32)
        };
        let bounds = || {
            let b = UsBounds {
                min_column: whole(0x6018, "RegionLocationMinX0")?,
                min_row: whole(0x601A, "RegionLocationMinY0")?,
                max_column: whole(0x601C, "RegionLocationMaxX1")?,
                max_row: whole(0x601E, "RegionLocationMaxY1")?,
            };
            (b.min_column <= b.max_column && b.min_row <= b.max_row).then_some(b)
        };
        Self {
            bounds: bounds(),
            spatial_format: match whole(0x6012, "RegionSpatialFormat") {
                Some(1) => UsSpatialFormat::TwoD,
                Some(2) => UsSpatialFormat::MMode,
                Some(3) => UsSpatialFormat::Spectral,
                Some(4) => UsSpatialFormat::Waveform,
                Some(5) => UsSpatialFormat::Graphics,
                _ => UsSpatialFormat::Unknown,
            },
            data_type: whole(0x6014, "RegionDataType"),
            flags: whole(0x6016, "RegionFlags"),
            units: [
                unit(whole(0x6024, "PhysicalUnitsXDirection")),
                unit(whole(0x6026, "PhysicalUnitsYDirection")),
            ],
            deltas: [
                real(0x602C, "PhysicalDeltaX"),
                real(0x602E, "PhysicalDeltaY"),
            ],
            reference_pixel: offset(0x6020, "ReferencePixelX0")
                .zip(offset(0x6022, "ReferencePixelY0"))
                .map(|(x, y)| [x, y]),
            reference_values: [
                real(0x6028, "ReferencePixelPhysicalValueX"),
                real(0x602A, "ReferencePixelPhysicalValueY"),
            ],
        }
    }

    pub fn contains(&self, column: u32, row: u32) -> bool {
        self.bounds.is_some_and(|b| {
            (b.min_column..=b.max_column).contains(&column)
                && (b.min_row..=b.max_row).contains(&row)
        })
    }

    /// Bit 0 of the flags: another region is drawn over this one where they
    /// overlap.
    pub fn is_low_priority(&self) -> bool {
        self.flags.is_some_and(|f| f & 1 == 1)
    }

    /// `[between columns, between rows]` in mm. Only for 2D regions measured
    /// in centimetres in both directions, because lengths and areas have no
    /// meaning in the others.
    pub fn mm_spacing(&self) -> Option<[f64; 2]> {
        if self.spatial_format != UsSpatialFormat::TwoD || self.units != [UsUnit::Centimetre; 2] {
            return None;
        }
        let [Some(x), Some(y)] = self.deltas else {
            return None;
        };
        let mm = [x.abs() * 10.0, y.abs() * 10.0];
        mm.iter().all(|v| v.is_finite() && *v > 0.0).then_some(mm)
    }
}

/// The region that a pixel belongs to, and [`UsRegion::mm_spacing`] for it.
///
/// Where regions overlap this is the first one of high priority, or else the
/// first one. There is no spacing when another region of the same priority
/// covers the pixel with a different scale, as nothing says which is right.
/// A measurement that leaves the region needs a check of every end point.
pub fn us_region_at(
    regions: &[UsRegion],
    column: u32,
    row: u32,
) -> Option<(&UsRegion, Option<[f64; 2]>)> {
    let here = || regions.iter().filter(|r| r.contains(column, row));
    // `min_by_key` gives the first of equal elements.
    let found = here().min_by_key(|r| r.is_low_priority())?;
    let spacing = found.mm_spacing().filter(|a| {
        here()
            .filter(|r| r.is_low_priority() == found.is_low_priority())
            .filter_map(UsRegion::mm_spacing)
            .all(|b| (0..2).all(|i| (a[i] - b[i]).abs() <= a[i] * 1e-6))
    });
    Some((found, spacing))
}

fn unit(value: Option<u32>) -> UsUnit {
    match value {
        Some(1) => UsUnit::Percent,
        Some(2) => UsUnit::Decibel,
        Some(3) => UsUnit::Centimetre,
        Some(4) => UsUnit::Second,
        Some(5) => UsUnit::Hertz,
        Some(6) => UsUnit::DecibelPerSecond,
        Some(7) => UsUnit::CentimetrePerSecond,
        Some(8) => UsUnit::SquareCentimetre,
        Some(9) => UsUnit::SquareCentimetrePerSecond,
        Some(10) => UsUnit::CubicCentimetre,
        Some(11) => UsUnit::CubicCentimetrePerSecond,
        Some(12) => UsUnit::Degree,
        _ => UsUnit::Unknown,
    }
}
