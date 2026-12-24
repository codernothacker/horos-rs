//! Lengths with their meaning. Only this crate can make them, so a distance that is not true
//! cannot be passed on as one that is.

macro_rules! millimetres {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
        pub struct $name(pub(crate) f64);

        impl $name {
            pub fn mm(self) -> f64 {
                self.0
            }
        }
    };
}

millimetres! {
    /// Length of a part of the centreline, along its bends.
    CentrelineMm
}
millimetres! {
    /// Straight distance between two patient points in one plane at a right angle to the
    /// centreline. The only one that is fit for a diameter, as far as the centreline runs
    /// along the vessel.
    AcrossMm
}
millimetres! {
    /// Straight distance between two patient points along the projection direction of a
    /// stretched view. True, but not at a right angle to the centreline: a vessel that is
    /// cut obliquely looks too wide, so this is no diameter.
    ProjectionMm
}
millimetres! {
    /// Straight distance through the patient between the points under two pixels. It is not
    /// the length of the line that joins them in the image.
    StraightMm
}

/// Whether distances along an axis of a curved image are true.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AxisDistance {
    /// Only on the centreline itself. Beside it the tissue is stretched on the outer side of a
    /// bend and compressed on the inner side.
    OnCentreline,
    /// Everywhere, at a right angle to the centreline.
    Across,
    /// Everywhere, but not at a right angle to the centreline.
    AlongProjection,
    /// Neither along the centreline nor across it: the axis follows the shadow of the
    /// centreline, which is shorter than the centreline.
    Neither,
}

/// Scale and meaning of the axes of a curved image. The pixels are square.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Axes {
    pub mm_per_pixel: f64,
    /// Along a row, from column to column.
    pub horizontal: AxisDistance,
    /// Along a column, from row to row.
    pub vertical: AxisDistance,
}

/// What a line between two pixels of a curved image measures.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Measurement {
    /// Both ends are on the centreline. In a stretched view this is the length along the
    /// drawn curve, not of the line.
    Centreline(CentrelineMm),
    Across(AcrossMm),
    Projection(ProjectionMm),
    /// The length of the line means nothing and must not be shown.
    NotTrue {
        straight: StraightMm,
    },
}
