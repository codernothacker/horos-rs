//! What is done away from the UI thread: reading, searching and saving.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use viewer_dicom_core::{Element, ElementKind, Elements};
use viewer_library::{FilesHeld, ImageId, Library, SeriesId, StudyId};

/// Bytes of one value in a text file. Pictures and the like are only told with their size.
const SAVED_VALUE: u64 = 1 << 20;

pub struct File {
    pub image: ImageId,
    pub path: PathBuf,
}

/// The files of a series, in the order of its images, and then those without images.
pub struct Files {
    pub series: SeriesId,
    pub all: Vec<File>,
    /// They stay where they are while the window knows them, also when they get compressed.
    _held: FilesHeld,
}

pub fn files(library: &Library, study: StudyId, series: Option<SeriesId>) -> Result<Files, String> {
    let failed = |e: viewer_library::Error| e.to_string();
    let _held = library.hold_files();
    let series = match series {
        Some(series) => series,
        None => {
            let all = library.study_files(study).map_err(failed)?;
            all.first().ok_or("The study has no files.")?.series
        }
    };
    let mut all: Vec<File> = Vec::new();
    let mut known = HashSet::new();
    let frames = library.frame_entries(series).map_err(failed)?;
    let frames = frames.into_iter().map(|e| (e.image, e.source.path));
    let others = library.series_files(series).map_err(failed)?;
    for (image, path) in frames.chain(others.into_iter().map(|f| (f.image, f.path))) {
        if known.insert(image) {
            all.push(File { image, path });
        }
    }
    match all.is_empty() {
        true => Err("The series has no files.".into()),
        false => Ok(Files { series, all, _held }),
    }
}

/// A file with a name for each of its lines that is the same in the next file.
pub struct Read {
    pub all: Elements,
    pub keys: Vec<u64>,
}

pub fn read(path: &Path, stop: &dyn Fn() -> bool) -> Result<Read, String> {
    let all = Elements::open(path, stop).map_err(|e| e.to_string())?;
    let mut keys: Vec<u64> = Vec::with_capacity(all.rows.len());
    // Those that the present line belongs to, with the line after their last one.
    let mut above: Vec<(u32, u64)> = Vec::new();
    for (i, row) in all.rows.iter().enumerate() {
        while above.last().is_some_and(|a| a.0 as usize <= i) {
            above.pop();
        }
        let mut hash = DefaultHasher::new();
        above.last().map(|a| a.1).hash(&mut hash);
        (row.tag, number(row)).hash(&mut hash);
        let key = hash.finish();
        keys.push(key);
        if row.end as usize > i + 1 {
            above.push((row.end, key));
        }
    }
    Ok(Read { all, keys })
}

fn number(row: &Element) -> u32 {
    match row.kind {
        ElementKind::Item(n) | ElementKind::Fragment(n) => n,
        _ => 0,
    }
}

/// The lines with these words in name, tag or value. None when nobody wants to know any more.
pub fn search(all: &Elements, words: &str, stop: &dyn Fn() -> bool) -> Option<Vec<u32>> {
    let words = words.trim().to_lowercase();
    // As in the table, in the standard and as one number.
    let digits: String = words
        .chars()
        .filter(|c| !matches!(c, ',' | '(' | ')' | ' '))
        .collect();
    let is_tag = digits.len() >= 4 && digits.chars().all(|c| c.is_ascii_hexdigit());
    let mut found = Vec::new();
    for (i, row) in all.rows.iter().enumerate() {
        if i.is_multiple_of(4096) && stop() {
            return None;
        }
        let tag = format!("{:04x}{:04x}", row.tag.0, row.tag.1);
        let is_item = !matches!(row.kind, ElementKind::Value | ElementKind::Sequence);
        if row.name().to_lowercase().contains(&words)
            || row.text.to_lowercase().contains(&words)
            || is_tag && !is_item && tag.contains(&digits)
        {
            found.push(i as u32);
        }
    }
    Some(found)
}

/// As Horos copies it.
pub fn line(row: &Element, value: &str) -> String {
    let tag = row.tag_text();
    if tag.is_empty() {
        return format!("{} {value}", row.name());
    }
    format!("{} ({tag}) {value}", row.name())
}

fn text(read: &Read, stop: &dyn Fn() -> bool, out: &mut impl Write) -> io::Result<()> {
    writeln!(out, "Transfer syntax {}", read.all.transfer_syntax)?;
    for fault in &read.all.faults {
        writeln!(out, "NOT COMPLETE: {}", fault.text)?;
    }
    writeln!(out)?;
    for (i, row) in read.all.rows.iter().enumerate() {
        if i.is_multiple_of(1024) && stop() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let (value, is_all) = match row.is_cut {
            true => read.all.value(i, SAVED_VALUE).map_err(io::Error::other)?,
            false => (row.text.to_string(), true),
        };
        let indent = "    ".repeat(row.depth.into());
        // Lines of a value stay below each other.
        let value = value
            .lines()
            .collect::<Vec<_>>()
            .join(&format!("\r\n{indent}    "));
        write!(out, "{indent}{} {}", row.tag_text(), row.vr_text())?;
        write!(out, " {}: {value}", row.name())?;
        if !is_all {
            write!(out, " ... ({} bytes)", row.len.unwrap_or(0))?;
        }
        write!(out, "\r\n")?;
    }
    Ok(())
}

/// The folder of a new file, unless it is that of the originals.
pub fn outside_library(path: &Path, library: &Path) -> Result<PathBuf, String> {
    let folder = path.parent().and_then(|p| p.canonicalize().ok());
    let folder = folder.ok_or("This folder does not exist.")?;
    match library.canonicalize() {
        Ok(library) if folder.starts_with(&library) => {
            Err("This folder belongs to the library. Choose another one.".into())
        }
        _ => Ok(folder),
    }
}

/// Writes all lines, as a file that is there whole or not at all. Never into the library,
/// whose files are the originals.
pub fn save(
    read: &Read,
    path: &Path,
    library: &Path,
    stop: &dyn Fn() -> bool,
) -> Result<(), String> {
    let folder = outside_library(path, library)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let part = folder.join(format!("{name}.{}.part", std::process::id()));
    let write = || -> io::Result<()> {
        let mut out = BufWriter::new(std::fs::File::create_new(&part)?);
        text(read, stop, &mut out)?;
        out.flush()?;
        out.get_ref().sync_all()?;
        drop(out);
        std::fs::rename(&part, path)
    };
    write().map_err(|e| {
        let _ = std::fs::remove_file(&part);
        // Without the path, which may have a name in it.
        format!("The file cannot be written: {}.", e.kind())
    })
}
