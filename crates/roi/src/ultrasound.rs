use crate::{Point, Shape, Spacing, measure::SpacingOrigin};
use viewer_dicom_core::{UsRegion, us_region_at};

/// Why an ROI on an ultrasound image has no measurement in mm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsSpacingError {
    /// Text, or a brush without pixels.
    NoOutline,
    /// The outline starts where no region is, or is not finite.
    OutsideRegions,
    /// The ROI starts in one region and leaves it, or covers another one.
    SeveralRegions,
    /// The region is not a 2D picture with centimetres in both directions.
    NotCalibrated,
    /// Overlapping regions give the same pixels different scales.
    AmbiguousScale,
}

impl std::fmt::Display for UsSpacingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            UsSpacingError::NoOutline => "this ROI has no outline",
            UsSpacingError::OutsideRegions => "the ROI is outside the calibrated regions",
            UsSpacingError::SeveralRegions => "the ROI is not inside a single ultrasound region",
            UsSpacingError::NotCalibrated => "the ultrasound region has no scale in mm",
            UsSpacingError::AmbiguousScale => "overlapping ultrasound regions differ in scale",
        })
    }
}

impl std::error::Error for UsSpacingError {}

/// Area of pixels, edges included: `[left, top, right, bottom]`.
type Area = [f64; 4];

impl Spacing {
    /// The scale of the ultrasound region that holds the whole of `outline`, which is
    /// [`crate::Roi::outline`] for an ROI. A region is the area of its pixels, so it
    /// reaches half a pixel beyond their centres. What counts for an ROI with an area
    /// is all of it, not only its edge.
    ///
    /// Horos gives the scale of the last region in cm to the whole image, so there
    /// lengths in any other region, or across two, are wrong without a warning.
    pub fn of_us_regions(outline: &Shape, regions: &[UsRegion]) -> Result<Self, UsSpacingError> {
        let pieces = pieces(outline);
        let start = pieces.first().ok_or(UsSpacingError::NoOutline)?[0];
        let pixel = |v: f64| {
            let v = (v + 0.5).floor();
            (0.0..=f64::from(u32::MAX)).contains(&v).then_some(v as u32)
        };
        let (region, scale) = pixel(start.x)
            .zip(pixel(start.y))
            .and_then(|(column, row)| us_region_at(regions, column, row))
            .ok_or(UsSpacingError::OutsideRegions)?;
        let area = pixels(region).ok_or(UsSpacingError::OutsideRegions)?;
        let ends = || pieces.iter().flatten();
        if !ends().all(|p| inside(*p, area)) {
            return Err(UsSpacingError::SeveralRegions);
        }

        // `us_region_at` ranks regions by priority, then by order. So only a region
        // that beats this one, or has the same priority and another scale, matters
        // somewhere between the start and the rest of the ROI.
        let own = region.mm_spacing().ok_or(UsSpacingError::NotCalibrated)?;
        let mut earlier = true;
        for other in regions {
            if std::ptr::eq(other, region) {
                earlier = false;
                continue;
            }
            let (low, other_low) = (region.is_low_priority(), other.is_low_priority());
            let beats = (low && !other_low) || (low == other_low && earlier);
            let rescales = low == other_low
                && other
                    .mm_spacing()
                    .is_some_and(|s| (0..2).any(|i| (s[i] - own[i]).abs() > own[i] * 1e-6));
            if !(beats || rescales) {
                continue;
            }
            if pixels(other).is_some_and(|a| touches(outline, &pieces, a)) {
                return Err(if rescales {
                    UsSpacingError::AmbiguousScale
                } else {
                    UsSpacingError::SeveralRegions
                });
            }
        }
        let [col, row] = scale.ok_or(UsSpacingError::AmbiguousScale)?;
        Self::from_origin(col, row, SpacingOrigin::Ultrasound).ok_or(UsSpacingError::NotCalibrated)
    }
}

/// Straight pieces of the outline, closed for shapes with an area. A point is one
/// piece without length, and a brush its pixels.
fn pieces(shape: &Shape) -> Vec<[Point; 2]> {
    match shape {
        Shape::Point(p) => vec![[*p, *p]],
        Shape::Brush(m) => {
            let (x, y, width, _) = m.bounds();
            let on = m.data().iter().enumerate().filter(|(_, v)| **v != 0);
            on.map(|(i, _)| {
                let (col, row) = (i % width as usize, i / width as usize);
                Point::new(f64::from(x) + col as f64, f64::from(y) + row as f64)
            })
            .map(|p| [p, p])
            .collect()
        }
        Shape::OpenPolygon(p) => {
            let mut all = shape.segments();
            if let (Some(first), Some(last)) = (p.first(), p.last()) {
                all.push([*last, *first]);
            }
            all
        }
        _ => shape.segments(),
    }
}

fn pixels(region: &UsRegion) -> Option<Area> {
    let b = region.bounds?;
    Some([
        f64::from(b.min_column) - 0.5,
        f64::from(b.min_row) - 0.5,
        f64::from(b.max_column) + 0.5,
        f64::from(b.max_row) + 0.5,
    ])
}

fn inside(p: Point, [left, top, right, bottom]: Area) -> bool {
    (left..=right).contains(&p.x) && (top..=bottom).contains(&p.y)
}

/// Whether the shape, or its edge if it has no area, meets the inside of `area`.
fn touches(shape: &Shape, pieces: &[[Point; 2]], area: Area) -> bool {
    let [left, top, right, bottom] = area;
    let middle = Point::new((left + right) / 2.0, (top + bottom) / 2.0);
    let around = match shape {
        // `contains` is `false` for open polygons, but they have an area.
        Shape::OpenPolygon(p) => Shape::ClosedPolygon(p.clone()).contains(middle),
        _ => shape.contains(middle),
    };
    around || pieces.iter().any(|s| crosses(*s, area))
}

/// Whether part of the segment lies inside `area`, not only on its border.
fn crosses([a, b]: [Point; 2], [left, top, right, bottom]: Area) -> bool {
    // The part of the segment, as fractions of its length, between two limits.
    let between = |from: f64, to: f64, low: f64, high: f64| {
        let d = to - from;
        if d == 0.0 {
            let within = low < from && from < high;
            return if within { (0.0, 1.0) } else { (1.0, 0.0) };
        }
        let (s, t) = ((low - from) / d, (high - from) / d);
        (s.min(t), s.max(t))
    };
    let x = between(a.x, b.x, left, right);
    let y = between(a.y, b.y, top, bottom);
    let (start, end) = (x.0.max(y.0).max(0.0), x.1.min(y.1).min(1.0));
    start < end
}
