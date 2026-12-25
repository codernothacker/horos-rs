//! Texts about studies, numbers and sizes.

use super::date;
use viewer_library::{SeriesRow, StudyRow, StudyStatus, display_name};

pub fn count(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

pub fn studies(n: usize) -> String {
    count(n as u64, "study", "studies")
}

/// `frames` are what the list calls images. Files are named when there are not as many.
pub fn images(frames: u64, files: u64) -> String {
    let images = count(frames, "image", "images");
    if frames == files {
        images
    } else {
        format!("{images} in {}", count(files, "file", "files"))
    }
}

pub fn size(bytes: u64) -> String {
    let value = bytes as f64;
    match bytes {
        0..1000 => count(bytes, "byte", "bytes"),
        1000..1_000_000 => format!("{:.0} KB", value / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", value / 1e6),
        _ => format!("{:.1} GB", value / 1e9),
    }
}

pub fn status(status: StudyStatus) -> &'static str {
    match status {
        StudyStatus::Empty => "No status",
        StudyStatus::Unread => "Unread",
        StudyStatus::Reviewed => "Reviewed",
        StudyStatus::Dictated => "Dictated",
        StudyStatus::Validated => "Validated",
    }
}

/// Local date and time, as in the list.
pub fn time(seconds: i64) -> String {
    super::dates::time(seconds)
}

/// Whose study it is, and which one.
pub fn study(row: &StudyRow) -> String {
    let name = match display_name(&row.patient_name) {
        name if name.is_empty() => "No name".to_owned(),
        name => name,
    };
    let parts = [
        name,
        row.patient_id.clone(),
        date(&row.study_date),
        row.modalities.join(" "),
        row.description.clone(),
    ];
    let parts = parts.into_iter().filter(|p| !p.is_empty());
    parts.collect::<Vec<_>>().join(", ")
}

pub fn series(series: &SeriesRow) -> String {
    let mut title = match series.series_number {
        Some(n) => format!("{n}  "),
        None => String::new(),
    };
    title += match (series.description.as_str(), series.protocol.as_str()) {
        ("", "") => "Series",
        ("", protocol) => protocol,
        (description, _) => description,
    };
    if !series.split_label.is_empty() {
        title += &format!(" ({})", series.split_label);
    }
    if let Some(from) = &series.merged_from {
        let mut whence = vec!["merged".to_owned(), date(&from.study.study_date)];
        whence.retain(|w| !w.trim().is_empty());
        title += &format!(" [{}]", whence.join(", "));
        if from.other_patient {
            // First, because the end is cut off where there is little room.
            let name = display_name(&from.study.patient_name);
            title = format!("OTHER PATIENT {name}: {title}");
        }
    }
    title
}

/// Name of a file from outside, without its folder.
pub fn file(name: &str, path: &std::path::Path) -> String {
    match (name, path.file_name()) {
        ("", Some(name)) => name.to_string_lossy().into_owned(),
        (name, _) => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(studies(1), "1 study");
        assert_eq!(images(1, 1), "1 image");
        assert_eq!(images(12, 3), "12 images in 3 files");
        assert_eq!(size(1), "1 byte");
        assert_eq!(size(999), "999 bytes");
        assert_eq!(size(8_400), "8 KB");
        assert_eq!(size(1_250_000), "1.2 MB");
        assert_eq!(size(3_000_000_000), "3.0 GB");
    }
}
