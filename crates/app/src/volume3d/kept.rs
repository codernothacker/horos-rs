//! How a series was left in 3D, for the next time it is opened, as Horos keeps it: view, curve,
//! crop, cuts and path. One file for each series and kind of window, beside the library.
//!
//! The file names the series by its UIDs and says which volume it was. Another volume, for
//! example after more images have arrived, begins afresh.

use super::scene::{SavedScene, Scene};
use crate::settings::write_whole;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use viewer_library::SeriesRow;
use viewer_mpr::Grid;

const FOLDER: &str = "3d-kept";
/// The series that were left first are forgotten.
const MOST: usize = 300;
/// Paths with many keys have some thousand bytes.
const LARGEST: u64 = 4 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Projection,
    Rendering,
    Inside,
}

/// Where it is for a series.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    folder: PathBuf,
    series: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Kept {
    series: Vec<String>,
    volume: Vec<f64>,
    scene: SavedScene,
}

/// FNV-1a, which is the same in each version of the program.
fn number(texts: &[String]) -> u64 {
    let bytes = texts.iter().flat_map(|t| t.bytes().chain([0]));
    bytes.fold(0xcbf2_9ce4_8422_2325, |n, b| {
        (n ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Size and place of a volume.
fn volume(grid: &Grid) -> Vec<f64> {
    let first = grid.first_slice();
    let mut all: Vec<f64> = grid.dims().map(f64::from).into();
    for v in [
        first.origin,
        first.row_dir,
        first.col_dir,
        grid.slice_step(),
    ] {
        all.extend(v);
    }
    all.extend([first.row_spacing, first.col_spacing]);
    all
}

impl Place {
    /// `None` for a series that has no UID to know it by.
    pub fn of(library: &Path, row: &SeriesRow) -> Option<Self> {
        let mut series = row.series_instance_uids.clone();
        if series.is_empty() {
            return None;
        }
        series.sort();
        series.push(row.split_label.clone());
        let folder = library.join(FOLDER);
        Some(Self { folder, series })
    }

    fn file(&self, kind: Kind, end: &str) -> PathBuf {
        let kind = match kind {
            Kind::Projection => "mip",
            Kind::Rendering => "vr",
            Kind::Inside => "endo",
        };
        let name = format!("{:016x}-{kind}.{end}", number(&self.series));
        self.folder.join(name)
    }

    /// What was kept, and the file of its cuts.
    pub fn read(&self, kind: Kind, grid: &Grid) -> Option<(SavedScene, PathBuf)> {
        let file = self.file(kind, "json");
        if std::fs::metadata(&file).ok()?.len() > LARGEST {
            return None;
        }
        let kept: Kept = serde_json::from_slice(&std::fs::read(&file).ok()?).ok()?;
        let same = kept.series == self.series && kept.volume == volume(grid);
        same.then(|| (kept.scene, self.file(kind, "cuts")))
    }

    /// When a window is closed. `cuts` is the file of the window, which goes with it. Without
    /// a change nothing is kept, and what was kept before is forgotten.
    pub fn write(&self, scene: &Scene, cuts: &Path) {
        let kind = scene.kept_as();
        let (file, hidden) = (self.file(kind, "json"), self.file(kind, "cuts"));
        // Never an old one of both with a new one.
        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_file(&hidden);
        if !scene.is_changed() {
            return;
        }
        let kept = Kept {
            series: self.series.clone(),
            volume: volume(scene.volume.grid()),
            scene: scene.save_kept(),
        };
        let Ok(bytes) = serde_json::to_vec(&kept) else {
            return;
        };
        if std::fs::create_dir_all(&self.folder).is_err() {
            return;
        }
        if kept.scene.has_cuts() && std::fs::rename(cuts, &hidden).is_err() {
            return;
        }
        if write_whole(&file, &bytes).is_err() {
            let _ = std::fs::remove_file(&hidden);
        }
        forget(&self.folder);
    }
}

fn forget(folder: &Path) {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut all: Vec<_> = files
        .filter(|f| f.path().extension().is_some_and(|e| e == "json"))
        .filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path())))
        .collect();
    if all.len() > MOST {
        all.sort();
        for (_, file) in &all[..all.len() - MOST] {
            let _ = std::fs::remove_file(file);
            let _ = std::fs::remove_file(file.with_extension("cuts"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_are_forgotten_with_their_cuts() {
        let folder = tempfile::tempdir().unwrap();
        let at = |i: usize, end: &str| folder.path().join(format!("{i:03}.{end}"));
        let begin = std::time::SystemTime::UNIX_EPOCH;
        for i in 0..MOST + 2 {
            std::fs::write(at(i, "cuts"), "").unwrap();
            let file = std::fs::File::create(at(i, "json")).unwrap();
            let when = begin + std::time::Duration::from_secs(1000 + i as u64);
            file.set_modified(when).unwrap();
        }
        forget(folder.path());
        for (i, there) in [(0, false), (1, false), (2, true), (MOST + 1, true)] {
            assert_eq!([at(i, "json").exists(), at(i, "cuts").exists()], [there; 2]);
        }
    }

    /// By hand, from the definition of FNV-1a: the number of "a".
    #[test]
    fn names_stay_the_same() {
        let of_a = (0xcbf2_9ce4_8422_2325u64 ^ 0x61).wrapping_mul(0x0100_0000_01b3);
        assert_eq!(of_a, 0xaf63_dc4c_8601_ec8c);
        assert_eq!(number(&["a".into()]), of_a.wrapping_mul(0x0100_0000_01b3));
        assert_ne!(number(&["a".into(), "b".into()]), number(&["ab".into()]));
    }
}
