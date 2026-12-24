//! Pictures as files of their own, and the names that they get.

use super::Format;
use crate::volume3d::{Pixels, write_beside, write_png};
use image::ExtendedColorType::Rgb8;
use image::ImageEncoder;
use image::codecs::{jpeg::JpegEncoder, tiff::TiffEncoder};
use std::path::Path;
use viewer_library::{StudyRow, display_name};

/// Of 100. Without coarser colours, so that text and lines stay sharp.
const JPEG_QUALITY: u8 = 92;
/// Letters of one part of a name. Paths in Windows may not become long.
const LONGEST: usize = 60;

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Tiff => "tif",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4",
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Tiff => "TIFF",
        }
    }
}

/// The file is there as a whole or not at all.
pub fn write_picture(path: &Path, pixels: &Pixels, format: Format) -> Result<(), String> {
    let Pixels { rgb, size } = pixels;
    let [width, height] = *size;
    let to_io = |e: image::ImageError| match e {
        image::ImageError::IoError(e) => e,
        e => std::io::Error::other(e.to_string()),
    };
    match format {
        Format::Mp4 | Format::Png => write_png(path, pixels),
        Format::Jpeg => write_beside(path, |out| {
            let encoder = JpegEncoder::new_with_quality(out, JPEG_QUALITY);
            let done = encoder.write_image(rgb, width, height, Rgb8);
            done.map_err(to_io)
        }),
        Format::Tiff => write_beside(path, |out| {
            // The encoder goes back in what it writes.
            let mut whole = std::io::Cursor::new(Vec::new());
            let encoder = TiffEncoder::new(&mut whole);
            let done = encoder.write_image(rgb, width, height, Rgb8);
            done.map_err(to_io)?;
            out.write_all(whole.get_ref())
        }),
    }
}

/// Without signs that Windows does not take, and not too long. Can be empty.
fn plain(text: &str) -> String {
    let allowed = |c: char| match c {
        '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
        c if c.is_control() => ' ',
        c => c,
    };
    let text: String = text.chars().map(allowed).take(LONGEST).collect();
    let words: Vec<&str> = text.split_whitespace().collect();
    // Neither hidden nor a way out of the folder.
    words.join(" ").trim_matches(['.', ' ']).to_owned()
}

/// Of the folder for the pictures of a study. It names the patient.
pub fn of_study(study: &StudyRow) -> String {
    let parts = [
        display_name(&study.patient_name),
        study.description.clone(),
        study.study_date.clone(),
    ];
    let parts: Vec<String> = parts.iter().map(|p| plain(p)).collect();
    let name = parts.join(" - ");
    let name = name.trim_matches(['-', ' ']);
    if name.is_empty() || parts[0].is_empty() {
        // Not the name of a device, such as CON.
        return format!("Images {name}").trim().to_owned();
    }
    format!("Images {name}")
}

/// Of the folder for a series, `place` from 0.
pub fn of_series(place: usize, series: &(Option<i32>, String), named: bool) -> String {
    let count = format!("Series {:03}", place + 1);
    let about = plain(&series.1);
    if named && !about.is_empty() {
        format!("{count} - {about}")
    } else {
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_good_for_windows() {
        for (text, name) in [
            ("Thorax/Abdomen: 5 mm", "Thorax_Abdomen_ 5 mm"),
            ("..\\..\\up", "_.._up"),
            ("ends with a dot. ", "ends with a dot"),
            ("two\r\n  lines", "two lines"),
            ("???", "___"),
            ("", ""),
        ] {
            assert_eq!(plain(text), name);
        }
        assert_eq!(plain(&"x".repeat(300)).len(), LONGEST);
        let series = (Some(3), "Axial".to_owned());
        assert_eq!(of_series(0, &series, false), "Series 001");
        assert_eq!(of_series(0, &series, true), "Series 001 - Axial");
    }

    #[test]
    fn every_format_can_be_read_again() {
        let folder = tempfile::tempdir().unwrap();
        let size = [67, 41];
        let rgb: Vec<u8> = (0..size[0] * size[1])
            .flat_map(|i| [(i % 67 * 3) as u8, (i / 67 * 5) as u8, 90])
            .collect();
        let pixels = Pixels {
            rgb: rgb.clone(),
            size,
        };
        for format in [Format::Png, Format::Jpeg, Format::Tiff] {
            let path = folder.path().join(format!("a.{}", format.extension()));
            write_picture(&path, &pixels, format).unwrap();
            let read = image::open(&path).unwrap().to_rgb8();
            assert_eq!(<[u32; 2]>::from(read.dimensions()), size);
            let off = rgb.iter().zip(read.as_raw()).map(|(a, b)| a.abs_diff(*b));
            let most = off.max().unwrap();
            assert!(
                most <= if format == Format::Jpeg { 12 } else { 0 },
                "{most}"
            );
        }
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 3);
    }
}
