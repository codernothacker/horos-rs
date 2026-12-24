//! For the part `volume3d` of the flow. Studies are numbered from 4000.

use super::dicom::{Files, numbered_slices};
use std::path::Path;

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    numbered_slices(&mut files, 4000, "Solid")?;
    Ok(files.count)
}
