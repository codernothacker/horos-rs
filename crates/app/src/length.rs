//! Lengths and areas as they are written on images: the same length has the same unit in every
//! window, 2D, MPR, curved MPR and 3D, by one setting of the user.
//!
//! Only for what is seen on the screen, and in pictures made of it. Tables, reports and DICOM
//! files keep their units whatever the setting is: they use [`exact_in`] with [`Unit::Cm`], or
//! their own.
//!
//! Positions in the patient and the thickness of slices and slabs stay in mm, as in Horos.

use serde::{Deserialize, Serialize};
use viewer_engine::ScaleBar;
use viewer_roi::format_length_mm;

/// Of lengths on images.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unit {
    /// As in Horos (`+[ROI formattedLength:]`): cm from 1 cm on, mm below it, and µm below
    /// 0.1 mm.
    #[default]
    Cm,
    /// Never cm, but µm below 0.1 mm too.
    Mm,
}

impl Unit {
    pub const ALL: [Self; 2] = [Self::Cm, Self::Mm];
}

/// One for the program, because lengths are written in many places and by several threads. A
/// test has its own.
#[cfg(not(test))]
mod current {
    use super::Unit;
    use std::sync::atomic::{AtomicBool, Ordering};

    static IN_MM: AtomicBool = AtomicBool::new(false);

    pub fn get() -> Unit {
        match IN_MM.load(Ordering::Relaxed) {
            true => Unit::Mm,
            false => Unit::Cm,
        }
    }

    pub fn set(unit: Unit) {
        IN_MM.store(unit == Unit::Mm, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod current {
    use super::Unit;
    use std::cell::Cell;

    thread_local!(static UNIT: Cell<Unit> = const { Cell::new(Unit::Cm) });

    pub fn get() -> Unit {
        UNIT.get()
    }

    pub fn set(unit: Unit) {
        UNIT.set(unit);
    }
}

/// What the user has chosen. Texts that are kept between frames are made again when it changes.
pub use current::get as unit;
/// Before each frame, from the settings.
pub use current::set as use_unit;

/// A length for a measurement in the image itself, to 0.01 mm or better: `2.561 cm`.
pub fn exact(mm: f64) -> String {
    exact_in(mm, unit())
}

/// [`exact`] in a unit that does not follow the setting.
pub fn exact_in(mm: f64, unit: Unit) -> String {
    // 9.99999 mm is 1 cm, as the digits say.
    let mm = if (9.9995..10.0).contains(&mm) {
        10.0
    } else {
        mm
    };
    match unit {
        Unit::Mm if mm.abs() >= 10.0 => format!("{mm:.2} mm"),
        _ => format_length_mm(mm),
    }
}

/// A length that is not known better than to 0.1 mm, such as between points in a volume:
/// `2.91 cm`, `7.4 mm`.
pub fn short(mm: f64) -> String {
    match (mm.abs(), unit()) {
        (v, _) if v > 0.0 && v < 0.1 => format_length_mm(mm),
        (v, Unit::Cm) if v >= 9.95 => format!("{:.2} cm", mm / 10.0),
        _ => format!("{mm:.1} mm"),
    }
}

/// Of an outline: cm² from 1 cm² on, or always mm².
pub fn area(mm2: f64) -> String {
    area_in(mm2, unit())
}

/// [`area`] in a unit that does not follow the setting.
pub fn area_in(mm2: f64, unit: Unit) -> String {
    match unit {
        Unit::Cm if mm2 >= 100.0 => format!("{:.3} cm\u{b2}", mm2 / 100.0),
        Unit::Mm if mm2 >= 100.0 => format!("{mm2:.1} mm\u{b2}"),
        _ => format!("{mm2:.3} mm\u{b2}"),
    }
}

/// Beside a scale: `5 cm`, or `50 mm`.
pub fn bar(bar: &ScaleBar) -> String {
    match unit() {
        // Rounded as the engine rounds its own label.
        Unit::Mm if bar.mm >= 9.999 => format!("{} mm", (bar.mm * 1e6).round() / 1e6),
        _ => bar.label.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_length_has_the_same_unit_in_every_window() {
        for (mm, in_cm, in_mm) in [
            (104.4, ["10.440 cm", "10.44 cm"], ["104.40 mm", "104.4 mm"]),
            (29.1, ["2.910 cm", "2.91 cm"], ["29.10 mm", "29.1 mm"]),
            (10.0, ["1.000 cm", "1.00 cm"], ["10.00 mm", "10.0 mm"]),
            (9.999_99, ["1.000 cm", "1.00 cm"], ["10.00 mm", "10.0 mm"]),
            (9.94, ["9.940 mm", "9.9 mm"], ["9.940 mm", "9.9 mm"]),
            (0.5, ["0.500 mm", "0.5 mm"], ["0.500 mm", "0.5 mm"]),
            (0.04, ["40.0 µm", "40.0 µm"], ["40.0 µm", "40.0 µm"]),
        ] {
            use_unit(Unit::Cm);
            assert_eq!([exact(mm), short(mm)], in_cm);
            use_unit(Unit::Mm);
            assert_eq!([exact(mm), short(mm)], in_mm);
            // Whatever the user has chosen for the screen.
            assert_eq!(exact_in(mm, Unit::Cm), in_cm[0]);
        }
        assert_eq!(short(0.0), "0.0 mm");
    }

    #[test]
    fn areas_and_scales_follow() {
        let scale = |mm: f64, label: &str| ScaleBar {
            mm,
            pixels: 100.0,
            label: label.into(),
        };
        let (long, small) = (scale(50.0, "5 cm"), scale(5.0, "5 mm"));
        assert_eq!([area(250.0), area(99.0)], ["2.500 cm²", "99.000 mm²"]);
        assert_eq!([bar(&long), bar(&small)], ["5 cm", "5 mm"]);
        use_unit(Unit::Mm);
        assert_eq!([area(250.0), area(99.0)], ["250.0 mm²", "99.000 mm²"]);
        assert_eq!([bar(&long), bar(&small)], ["50 mm", "5 mm"]);
        assert_eq!(area_in(250.0, Unit::Cm), "2.500 cm²");
    }
}
