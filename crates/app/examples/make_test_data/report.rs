//! For the part `report` of the flow. Studies are numbered from 8000.

use super::dicom::{Files, numbered_slices};
use std::path::Path;

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    numbered_slices(&mut files, 8000, "Letter")?;
    Ok(files.count)
}
