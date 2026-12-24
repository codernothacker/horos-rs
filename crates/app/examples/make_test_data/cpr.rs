//! For the part `cpr` of the flow. Studies are numbered from 5000.

use super::dicom::{Files, numbered_slices};
use std::path::Path;

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    numbered_slices(&mut files, 5000, "Curved")?;
    Ok(files.count)
}
