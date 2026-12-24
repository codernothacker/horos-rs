//! For the part `media` of the flow. Studies are numbered from 7000.

use super::dicom::{Files, numbered_slices};
use std::path::Path;

pub fn make(folder: &Path) -> std::io::Result<usize> {
    let mut files = Files::new(folder);
    numbered_slices(&mut files, 7000, "Disc")?;
    Ok(files.count)
}
