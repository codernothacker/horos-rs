//! Where the main window was when the program ended, for the next start. It belongs to the
//! screens of this computer, so it is not in the folder of the library, which can lie on a
//! drive that several computers use.

use crate::settings::write_whole;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const FILE: &str = "viewer-window.json";
/// In points, without what Windows draws around it.
pub const USUAL: [f32; 2] = [1280.0, 800.0];
pub const LEAST: [f32; 2] = [480.0, 360.0];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    /// Left, top, right and bottom with the frame, in pixels of the whole desktop. Of a window
    /// that fills the screen it is what it goes back to.
    pub normal: [i32; 4],
    /// Of the monitor: 96 is 100 %.
    pub dpi: u32,
    pub maximised: bool,
}

/// A monitor without the taskbar.
#[derive(Clone, Copy, Debug)]
pub struct Monitor {
    pub work: [i32; 4],
    pub dpi: u32,
}

impl Place {
    fn is_sane(&self) -> bool {
        let [left, top, right, bottom] = self.normal;
        let near = self.normal.iter().all(|v| (-200_000..=200_000).contains(v));
        near && right - left >= 100 && bottom - top >= 100 && (48..=960).contains(&self.dpi)
    }

    /// The place on `monitor`, on which most of it was. None when it cannot be reached there,
    /// or when everything has another size there now.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn on(&self, monitor: Option<Monitor>) -> Option<[i32; 4]> {
        let Monitor { work, dpi } = monitor.filter(|m| m.dpi == self.dpi)?;
        let pixels = |points: f32| (points * dpi as f32 / 96.0).round() as i32;
        let [left, top, right, bottom] = self.normal;
        // Enough of the title bar has to be there to take it with the mouse.
        let wide = right.min(work[2]) - left.max(work[0]);
        let bar = top + pixels(16.0);
        if wide < pixels(120.0).min(right - left) || bar < work[1] || bar > work[3] {
            return None;
        }
        let right = right.max(left + pixels(LEAST[0]));
        let bottom = bottom.max(top + pixels(LEAST[1]));
        Some(fitted([left, top, right, bottom], work))
    }

    pub fn load(file: &Path) -> Option<Self> {
        let text = std::fs::read(file).ok()?;
        serde_json::from_slice(&text).ok().filter(Self::is_sane)
    }

    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        if !self.is_sane() || Self::load(file) == Some(*self) {
            return Ok(());
        }
        if let Some(folder) = file.parent() {
            std::fs::create_dir_all(folder)?;
        }
        write_whole(file, &serde_json::to_vec(self)?)
    }
}

/// None when nothing is remembered, as for windows that a script drives.
pub fn file(unattended: bool) -> Option<PathBuf> {
    let folder = crate::settings::computer_folder().ok()?;
    (!unattended).then(|| folder.join(FILE))
}

/// Left, top, right and bottom of a window that has to be within `area`: moved as little as
/// needed, and smaller only when there is no other way.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn fitted(window: [i32; 4], area: [i32; 4]) -> [i32; 4] {
    let one = |from: i32, to: i32, first: i32, last: i32| {
        let size = (to - from).min(last - first);
        let from = from.clamp(first, last - size);
        [from, from + size]
    };
    let [left, right] = one(window[0], window[2], area[0], area[2]);
    let [top, bottom] = one(window[1], window[3], area[1], area[3]);
    [left, top, right, bottom]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// At 200 %, with a taskbar below.
    const LARGE: Monitor = Monitor {
        work: [0, 0, 3456, 2064],
        dpi: 192,
    };
    const PLACE: Place = Place {
        normal: [300, 200, 2700, 1800],
        dpi: 192,
        maximised: true,
    };

    #[test]
    fn a_window_comes_back_where_it_was_or_as_usual() {
        assert_eq!(PLACE.on(Some(LARGE)), Some(PLACE.normal));
        // Its monitor was removed, or has another scale now.
        assert_eq!(PLACE.on(None), None);
        for dpi in [96, 120, 240] {
            assert_eq!(PLACE.on(Some(Monitor { dpi, ..LARGE })), None);
        }
        let at = |normal| Place { normal, ..PLACE }.on(Some(LARGE));
        // Only a corner of it is there, or its title bar is above the screen or below.
        assert_eq!(at([3400, 200, 5800, 1800]), None);
        assert_eq!(at([300, -900, 2700, 700]), None);
        assert_eq!(at([300, 2060, 2700, 3660]), None);
        // Partly outside, it comes in.
        assert_eq!(at([2000, 1000, 4400, 2600]), Some([1056, 464, 3456, 2064]));
        assert_eq!(at([-200, -10, 2200, 1590]), Some([0, 0, 2400, 1600]));
        // Never larger than the screen, and never smaller than the program allows.
        assert_eq!(at([-100, 0, 6000, 4000]), Some(LARGE.work));
        assert_eq!(at([300, 200, 500, 400]), Some([300, 200, 1260, 920]));
        // A second monitor at the left.
        let left = Monitor {
            work: [-1920, 40, 0, 1080],
            dpi: 96,
        };
        let there = Place {
            normal: [-1800, 100, -600, 900],
            dpi: 96,
            maximised: false,
        };
        assert_eq!(there.on(Some(left)), Some(there.normal));
    }

    #[test]
    fn it_is_written_whole_and_damage_does_no_harm() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("not there yet").join(FILE);
        assert_eq!(Place::load(&file), None);
        PLACE.save(&file).unwrap();
        assert_eq!(Place::load(&file), Some(PLACE));
        // A window without a size, as while the program starts, changes nothing.
        let none = Place {
            normal: [0; 4],
            ..PLACE
        };
        none.save(&file).unwrap();
        assert_eq!(Place::load(&file), Some(PLACE));
        for damaged in [
            "",
            "{",
            "[]",
            r#"{"normal":[0,0,5,5],"dpi":96,"maximised":true}"#,
            r#"{"normal":[-2147483648,0,2147483647,900],"dpi":96,"maximised":true}"#,
            r#"{"normal":[0,0,900,900],"dpi":0,"maximised":true}"#,
        ] {
            std::fs::write(&file, damaged).unwrap();
            assert_eq!(Place::load(&file), None, "{damaged}");
        }
        assert_eq!(super::file(true), None);
        // Not with the studies.
        let library = crate::settings::default_library().unwrap();
        assert!(!super::file(false).unwrap().starts_with(library));
    }

    #[test]
    fn windows_fit_into_the_work_area() {
        // A screen at 200 % with a taskbar below, as pixels.
        let area = LARGE.work;
        assert_eq!(fitted([460, 448, 3036, 2112], area), [460, 400, 3036, 2064]);
        // Too large in one direction or in both.
        assert_eq!(fitted([200, 100, 2000, 2400], area), [200, 0, 2000, 2064]);
        assert_eq!(fitted([-50, 100, 4000, 2400], area), area);
        // Nothing to do.
        let good = [100, 100, 900, 800];
        assert_eq!(fitted(good, area), good);
        // A second monitor to the left, with the taskbar above.
        let area = [-1920, 40, 0, 1080];
        assert_eq!(fitted([-2000, 0, -1000, 700], area), [-1920, 40, -920, 740]);
        assert_eq!(fitted([-500, 900, 500, 1500], area), [-1000, 480, 0, 1080]);
    }
}
