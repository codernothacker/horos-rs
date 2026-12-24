//! Reads a DICOMDIR that nobody has checked.
//!
//! A path in it is never opened. The folder is listed first, without following
//! links, and a file name in the DICOMDIR can only pick from that list. So
//! nothing outside the folder is ever reached, whatever the DICOMDIR says.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use dicom_core::{Tag, VR};
use dicom_dictionary_std::tags;
use viewer_dicom_core::DicomFile;
use viewer_dicom_core::bounded::{BoundedError, Encoding, ITEM, Reader, SEQUENCE_END, UNDEFINED};

use crate::error::{Error, Result};
use crate::record::{Obj, fit, is_made_up, text};
use crate::wire;

/// Records that are read. Each names at most one file.
const MAX_RECORDS: usize = 1 << 20;
/// Files and folders that are listed.
const MAX_ENTRIES: usize = 1 << 20;
const MAX_FOLDERS: usize = 32;
/// Levels of records. Four are used, and private ones may add some.
const MAX_LEVELS: usize = 16;
/// A record is far smaller, also with an icon.
const MAX_RECORD: u64 = 16 << 20;

/// What a DICOMDIR says, with the files that are there.
///
/// The text comes from the DICOMDIR and may differ from that in the files.
/// What this program made up when it wrote the DICOMDIR is left out, and so is
/// a study date that the first file of the study does not have.
#[derive(Clone, Default)]
pub struct Dicomdir {
    pub patients: Vec<Patient>,
    /// Files of records outside of patients, such as hanging protocols.
    pub others: Vec<ListedFile>,
    /// DICOM files in the folder that no record names.
    pub unlisted: Vec<PathBuf>,
    /// What is wrong with the DICOMDIR and how often. It was read as far as
    /// possible.
    pub problems: Vec<(Problem, u64)>,
}

#[derive(Clone, Default)]
pub struct Patient {
    pub name: String,
    pub id: String,
    pub birth_date: String,
    pub sex: String,
    pub studies: Vec<Study>,
}

#[derive(Clone, Default)]
pub struct Study {
    pub uid: String,
    pub id: String,
    pub date: String,
    pub time: String,
    pub description: String,
    pub accession_number: String,
    pub series: Vec<Series>,
}

#[derive(Clone, Default)]
pub struct Series {
    pub uid: String,
    pub modality: String,
    pub number: Option<i32>,
    pub description: String,
    pub files: Vec<ListedFile>,
}

#[derive(Clone)]
pub struct ListedFile {
    /// Such as `IMAGE` or `SR DOCUMENT`.
    pub record_type: String,
    pub sop_class_uid: String,
    pub sop_instance_uid: String,
    pub transfer_syntax_uid: String,
    pub instance_number: Option<i32>,
    pub location: Location,
}

#[derive(Clone, PartialEq, Eq)]
pub enum Location {
    Found(PathBuf),
    /// Not in the folder. A file behind a link counts as missing.
    Missing,
    /// The name could lead out of the folder or is reserved in Windows. It was
    /// not looked for.
    Unsafe,
    /// The name fits more than one file when upper and lower case are the same.
    Ambiguous,
}

/// `Debug` leaves out names and paths, because they may name patients.
macro_rules! say_only_the_type {
    ($($t:ident),*) => {$(
        impl fmt::Debug for $t {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($t)).finish_non_exhaustive()
            }
        }
    )*};
}
say_only_the_type!(Patient, Study, Series, ListedFile);

impl fmt::Debug for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Found(_) => "Found",
            Self::Missing => "Missing",
            Self::Unsafe => "Unsafe",
            Self::Ambiguous => "Ambiguous",
        })
    }
}

impl fmt::Debug for Dicomdir {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Dicomdir")
            .field("patients", &self.patients.len())
            .field("files", &self.files().count())
            .field("unlisted", &self.unlisted.len())
            .field("problems", &self.problems)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Problem {
    /// The file ends early or its structure is broken from some point on.
    Damaged,
    /// A record could not be read and was left out.
    BadRecord,
    /// An offset that points to no record.
    BadOffset,
    /// An offset that leads back to a record that was reached before.
    Loop,
    /// A record that no other points to. Its place follows from the order.
    Unlinked,
    /// More records, files or folders than are read.
    TooMany,
    /// A folder that could not be listed.
    Unreadable,
}

impl Dicomdir {
    /// The DICOMDIR of a folder or medium, also when it is written in lower
    /// case, `DICOMDIR.` or `DICOMDIR;1`.
    pub fn find(folder: &Path) -> Option<PathBuf> {
        let mut found: Vec<PathBuf> = folder
            .read_dir()
            .ok()?
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter(|e| e.file_name().to_str().is_some_and(is_dicomdir))
            .map(|e| e.path())
            .collect();
        found.sort();
        found.into_iter().next()
    }

    /// Read a DICOMDIR and look for its files in the folder that it is in.
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_while(path, &mut || true)
    }

    /// The same as [`Self::open`]. Ends with [`Error::Cancelled`] soon after
    /// `go_on` says no. It is asked often.
    pub fn open_while(path: &Path, go_on: &mut dyn FnMut() -> bool) -> Result<Self> {
        let failed = Error::io("read the DICOMDIR");
        if !path.symlink_metadata().map_err(&failed)?.is_file() {
            return Err(Error::NotADicomdir);
        }
        let mut file = File::open(path).map_err(&failed)?;
        let len = file.metadata().map_err(&failed)?.len();
        let folder = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        let records = Records::read(&mut file, len, go_on)?;
        records.tree(&Listing::new(folder, path, go_on)?, go_on)
    }

    /// Whether a file has the name of a DICOMDIR.
    pub fn is_name_of(path: &Path) -> bool {
        let name = path.file_name().and_then(|n| n.to_str());
        name.is_some_and(is_dicomdir)
    }

    /// The DICOMDIRs in the folders directly in this one, in the order of
    /// their names. Links are not followed. `None` when `go_on` says no.
    pub fn find_below(folder: &Path, go_on: &mut dyn FnMut() -> bool) -> Option<Vec<PathBuf>> {
        let mut out = Vec::new();
        for entry in folder.read_dir().into_iter().flatten().flatten() {
            if !go_on() {
                return None;
            }
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                out.extend(Self::find(&entry.path()));
            }
        }
        out.sort();
        Some(out)
    }

    /// Every file that a record names.
    pub fn files(&self) -> impl Iterator<Item = &ListedFile> {
        let series = self.patients.iter().flat_map(|p| &p.studies);
        let series = series.flat_map(|s| &s.series);
        series.flat_map(|s| &s.files).chain(&self.others)
    }

    /// The paths of the named files that are there, each once.
    pub fn found(&self) -> Vec<PathBuf> {
        let mut seen = HashSet::new();
        self.files()
            .filter_map(|f| match &f.location {
                Location::Found(path) => Some(path),
                _ => None,
            })
            .filter(|p| seen.insert(*p))
            .cloned()
            .collect()
    }

    /// How many named files are not there or were not looked for.
    pub fn not_found(&self) -> usize {
        let found = |f: &&ListedFile| !matches!(f.location, Location::Found(_));
        self.files().filter(found).count()
    }
}

fn asked(go_on: &mut dyn FnMut() -> bool) -> Result<()> {
    go_on().then_some(()).ok_or(Error::Cancelled)
}

fn is_dicomdir(name: &str) -> bool {
    normal(name) == "DICOMDIR"
}

/// A file name for a comparison: upper case, without the version and the dot
/// that some systems show for files on a disc.
fn normal(name: &str) -> String {
    let name = match name.rsplit_once(';') {
        Some((start, version)) if version.bytes().all(|b| b.is_ascii_digit()) => start,
        _ => name,
    };
    name.trim_end_matches(['.', ' ']).to_uppercase()
}

/// Whether Windows takes this for a device, or for something else than a name
/// in the folder.
fn is_unsafe(part: &str) -> bool {
    let bad = |c: char| c.is_control() || matches!(c, ':' | '<' | '>' | '"' | '|' | '?' | '*');
    let name = normal(part);
    if name.is_empty() || part.contains(bad) {
        return true;
    }
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let numbered = |s: &str| {
        let rest = s.strip_prefix("COM").or_else(|| s.strip_prefix("LPT"));
        rest.is_some_and(|r| {
            let mut chars = r.chars();
            let digit = |c| matches!(c, '0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}');
            chars.next().is_some_and(digit) && chars.next().is_none()
        })
    };
    ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem) || numbered(stem)
}

/// The names in a Referenced File ID, or `None` when one of them is unsafe.
fn parts(id: &str) -> Option<Vec<&str>> {
    let id = id.trim_matches(['\0', ' ']);
    // A slash comes from writers that took a path as it was.
    let parts: Vec<_> = id
        .split(['\\', '/'])
        .map(|p| p.trim_matches(['\0', ' ']))
        .collect();
    (parts.len() <= MAX_FOLDERS && !parts.iter().any(|p| is_unsafe(p))).then_some(parts)
}

/// The files in a folder. Links are left out.
#[derive(Default)]
struct Listing {
    /// By the names as [`normal`] gives them, with `/` between them.
    files: HashMap<String, Vec<PathBuf>>,
    problems: Vec<Problem>,
}

impl Listing {
    fn new(folder: &Path, dicomdir: &Path, go_on: &mut dyn FnMut() -> bool) -> Result<Self> {
        let mut out = Self::default();
        let mut count = 0;
        let mut open = vec![(folder.to_owned(), String::new(), 0)];
        while let Some((folder, prefix, depth)) = open.pop() {
            let Ok(entries) = folder.read_dir() else {
                out.problems.push(Problem::Unreadable);
                continue;
            };
            for entry in entries {
                asked(go_on)?;
                let Ok((entry, kind)) = entry.and_then(|e| e.file_type().map(|t| (e, t))) else {
                    out.problems.push(Problem::Unreadable);
                    continue;
                };
                count += 1;
                if count > MAX_ENTRIES {
                    out.problems.push(Problem::TooMany);
                    return Ok(out);
                }
                let path = entry.path();
                // No record can name it, but it is offered as not listed.
                let name = entry.file_name().to_string_lossy().into_owned();
                let key = format!("{prefix}{}", normal(&name));
                // In Windows a junction is a link here too.
                if kind.is_symlink() {
                    continue;
                } else if kind.is_dir() {
                    if depth + 1 < MAX_FOLDERS {
                        open.push((path, key + "/", depth + 1));
                    } else {
                        out.problems.push(Problem::TooMany);
                    }
                } else if kind.is_file() && path != dicomdir {
                    out.files.entry(key).or_default().push(path);
                }
            }
        }
        Ok(out)
    }

    fn find(&self, id: &str) -> Location {
        let Some(parts) = parts(id) else {
            return Location::Unsafe;
        };
        let key = parts.iter().map(|p| normal(p)).collect::<Vec<_>>();
        let Some(paths) = self.files.get(&key.join("/")) else {
            return Location::Missing;
        };
        if let [path] = &paths[..] {
            return Location::Found(path.clone());
        }
        // Only where upper and lower case differ: the exact name.
        let exact = |path: &&PathBuf| {
            let names = path.iter().rev().map(|n| n.to_string_lossy());
            names.zip(parts.iter().rev()).all(|(n, p)| n == *p)
        };
        let mut exact = paths.iter().filter(exact);
        match (exact.next(), exact.next()) {
            (Some(path), None) => Location::Found(path.clone()),
            _ => Location::Ambiguous,
        }
    }
}

/// Whether a file starts like DICOM.
fn looks_like_dicom(path: &Path) -> bool {
    let mut head = Vec::new();
    let read = File::open(path).and_then(|f| f.take(132).read_to_end(&mut head));
    read.is_ok()
        && (head.get(128..) == Some(b"DICM")
            || head.starts_with(b"DICM")
            || matches!(head.get(..4), Some([2 | 8, 0, _, 0])))
}

/// The study date in a file, or `None` when the file cannot tell.
fn study_date(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let head = wire::head(BufReader::new(&mut file), len).ok()?;
    let syntax = head.syntax.as_deref();
    if syntax == Some(wire::DEFLATED) || !head.preamble {
        return None;
    }
    let encoding = Encoding::of(syntax?);
    let mut reader = Reader::new(BufReader::new(file), head.data..len).ok()?;
    while reader.left(len) >= 8 {
        let header = reader.header(encoding, len).ok()?;
        if header.tag > tags::STUDY_DATE {
            break;
        }
        if header.tag == tags::STUDY_DATE {
            let value = reader.value(u64::from(header.len).min(64), len).ok()?;
            let value = String::from_utf8_lossy(&value).into_owned();
            return Some(fit(VR::DA, &value).unwrap_or_default());
        }
        wire::skip(&mut reader, encoding, &header, len, 0).ok()?;
    }
    Some(String::new())
}

struct Record {
    kind: String,
    used: bool,
    next: u64,
    lower: u64,
    /// Offset of the record that names the file instead (retired).
    shared: u64,
    data: Obj,
}

struct Records {
    list: Vec<Record>,
    by_offset: HashMap<u64, usize>,
    first: u64,
    /// Written by this program.
    ours: bool,
    problems: Vec<Problem>,
}

/// The records around a file, by their index in the tree.
#[derive(Clone, Copy, Default)]
struct Around {
    patient: Option<usize>,
    study: Option<usize>,
    series: Option<usize>,
}

impl Records {
    fn read<R: Read + Seek>(
        source: &mut R,
        len: u64,
        go_on: &mut dyn FnMut() -> bool,
    ) -> Result<Self> {
        let head = wire::head(BufReader::new(&mut *source), len)?;
        let syntax = head.syntax.unwrap_or_else(|| wire::EXPLICIT_LE.to_owned());
        if syntax == wire::DEFLATED {
            return Err(Error::NotADicomdir);
        }
        let encoding = Encoding::of(&syntax);
        let mut reader = Reader::new(&mut *source, head.data..len)?;
        let mut out = Self {
            list: Vec::new(),
            by_offset: HashMap::new(),
            first: 0,
            ours: head.ours,
            problems: Vec::new(),
        };
        let mut ranges = Vec::new();
        loop {
            if reader.left(len) < 8 {
                return Err(Error::NotADicomdir);
            }
            let header = reader.header(encoding, len)?;
            if header.tag == tags::DIRECTORY_RECORD_SEQUENCE {
                // Some writers give a length that is wrong. So records are read
                // as long as there are any, and the length only tells whether
                // something else may follow.
                let end = match header.len {
                    UNDEFINED => len,
                    n => reader.position().saturating_add(n.into()),
                };
                let found = out.find_items(&mut reader, encoding, end, &mut ranges, go_on);
                if found.is_err() {
                    out.problems.push(Problem::Damaged);
                }
                asked(go_on)?;
                break;
            }
            let first = tags::OFFSET_OF_THE_FIRST_DIRECTORY_RECORD_OF_THE_ROOT_DIRECTORY_ENTITY;
            if header.tag == first && header.len == 4 {
                let bytes = reader.array(len)?;
                out.first = u64::from(match encoding {
                    Encoding::ExplicitBe => u32::from_be_bytes(bytes),
                    _ => u32::from_le_bytes(bytes),
                });
                continue;
            }
            // Past the tag of the sequence, or another kind of file.
            if header.tag > tags::DIRECTORY_RECORD_SEQUENCE {
                return Err(Error::NotADicomdir);
            }
            wire::skip(&mut reader, encoding, &header, len, 0)?;
        }
        drop(reader);
        // `DicomFile` repairs character sets, so each record is given to it as
        // a file of its own.
        let start = wire::new_head(wire::DICOMDIR_CLASS, "1", &syntax);
        for (offset, range) in ranges {
            asked(go_on)?;
            let size = range.end - range.start;
            let mut bytes = start.clone();
            source
                .seek(SeekFrom::Start(range.start))
                .and_then(|_| source.by_ref().take(size).read_to_end(&mut bytes))
                .map_err(Error::io("read the DICOMDIR"))?;
            let file = std::panic::catch_unwind(|| DicomFile::from_bytes(bytes).ok());
            let Ok(Some(file)) = file else {
                out.problems.push(Problem::BadRecord);
                continue;
            };
            let data = file.data_set().clone();
            let number = |tag: Tag| {
                let element = data.get(tag);
                element.and_then(|e| e.to_int::<u32>().ok())
            };
            let offset_in = |tag| number(tag).unwrap_or(0).into();
            out.by_offset.insert(offset, out.list.len());
            out.list.push(Record {
                kind: text(&data, tags::DIRECTORY_RECORD_TYPE).to_uppercase(),
                used: number(tags::RECORD_IN_USE_FLAG) != Some(0),
                next: offset_in(tags::OFFSET_OF_THE_NEXT_DIRECTORY_RECORD),
                lower: offset_in(tags::OFFSET_OF_REFERENCED_LOWER_LEVEL_DIRECTORY_ENTITY),
                shared: offset_in(Tag(0x0004, 0x1504)),
                data,
            });
        }
        Ok(out)
    }

    /// Where the records are: the offset of each, and what is in it. `end` is
    /// where the sequence says that it ends.
    fn find_items<R: Read + Seek>(
        &mut self,
        reader: &mut Reader<R>,
        encoding: Encoding,
        end: u64,
        ranges: &mut Vec<(u64, std::ops::Range<u64>)>,
        go_on: &mut dyn FnMut() -> bool,
    ) -> Result<(), BoundedError> {
        let limit = reader.end();
        while reader.left(limit) >= 8 && go_on() {
            let offset = reader.position();
            let item = reader.header(encoding, limit)?;
            if item.tag == SEQUENCE_END {
                break;
            }
            if item.tag != ITEM {
                if offset >= end {
                    break;
                }
                return Err(wire::unexpected(reader));
            }
            if ranges.len() == MAX_RECORDS {
                self.problems.push(Problem::TooMany);
                break;
            }
            let start = reader.position();
            // The last record may claim more than there is.
            if item.len != UNDEFINED && u64::from(item.len) > reader.left(limit) {
                self.problems.push(Problem::Damaged);
                if limit - start <= MAX_RECORD {
                    ranges.push((offset, start..limit));
                }
                break;
            }
            wire::skip_item(reader, encoding, &item, limit, 1)?;
            // Without the delimiter.
            let after = match item.len {
                UNDEFINED => reader.position() - 8,
                _ => reader.position(),
            };
            if after - start > MAX_RECORD {
                self.problems.push(Problem::BadRecord);
            } else {
                ranges.push((offset, start..after));
            }
        }
        Ok(())
    }

    /// The parent of every record, and the order to go through them.
    fn walk(&mut self) -> (Vec<Option<usize>>, Vec<usize>) {
        let count = self.list.len();
        let mut parents = vec![None; count];
        let mut reached = vec![false; count];
        let mut order = Vec::with_capacity(count);
        let mut open = vec![(self.first, None, 0)];
        while let Some((offset, parent, level)) = open.pop() {
            if offset == 0 {
                continue;
            }
            let Some(at) = self.by_offset.get(&offset).copied() else {
                self.problems.push(Problem::BadOffset);
                continue;
            };
            if reached[at] || level == MAX_LEVELS {
                self.problems.push(Problem::Loop);
                continue;
            }
            reached[at] = true;
            parents[at] = parent;
            order.push(at);
            open.push((self.list[at].next, parent, level));
            open.push((self.list[at].lower, Some(at), level + 1));
        }
        // Writers with wrong offsets still write the records in order.
        let mut last = [None; 3];
        for at in 0..count {
            let level = match self.list[at].kind.as_str() {
                "PATIENT" => 0,
                "STUDY" => 1,
                "SERIES" => 2,
                _ => 3,
            };
            if !reached[at] && self.list[at].kind != "MRDR" {
                self.problems.push(Problem::Unlinked);
                parents[at] = last[..level].iter().rev().find_map(|l| *l);
                order.push(at);
            }
            if level < 3 {
                last[level] = Some(at);
                last[level + 1..].fill(None);
            }
        }
        (parents, order)
    }

    fn tree(mut self, listing: &Listing, go_on: &mut dyn FnMut() -> bool) -> Result<Dicomdir> {
        let (parents, order) = self.walk();
        let mut out = Dicomdir::default();
        // `None` for records that are not in use, with all below them.
        let mut around: Vec<Option<Around>> = vec![None; self.list.len()];
        let mut named = HashSet::new();
        for at in order {
            let record = &self.list[at];
            let mut place = match parents[at] {
                Some(parent) => match around[parent] {
                    Some(place) => place,
                    None => continue,
                },
                None => Around::default(),
            };
            if !record.used {
                continue;
            }
            // What we made up is no value.
            let get = |tag| match is_made_up(&record.data, tag, self.ours) {
                true => String::new(),
                false => text(&record.data, tag),
            };
            match record.kind.as_str() {
                "PATIENT" => {
                    place = Around {
                        patient: Some(out.patients.len()),
                        ..Around::default()
                    };
                    out.patients.push(Patient {
                        name: get(tags::PATIENT_NAME),
                        id: get(tags::PATIENT_ID),
                        birth_date: get(tags::PATIENT_BIRTH_DATE),
                        sex: get(tags::PATIENT_SEX),
                        studies: Vec::new(),
                    });
                }
                "STUDY" => {
                    place.series = None;
                    let studies = &mut patient(&mut out.patients, &mut place).studies;
                    place.study = Some(studies.len());
                    studies.push(Study {
                        uid: get(tags::STUDY_INSTANCE_UID),
                        id: get(tags::STUDY_ID),
                        date: get(tags::STUDY_DATE),
                        time: get(tags::STUDY_TIME),
                        description: get(tags::STUDY_DESCRIPTION),
                        accession_number: get(tags::ACCESSION_NUMBER),
                        series: Vec::new(),
                    });
                }
                "SERIES" => {
                    let series = &mut study(&mut out.patients, &mut place).series;
                    place.series = Some(series.len());
                    series.push(Series {
                        uid: get(tags::SERIES_INSTANCE_UID),
                        modality: get(tags::MODALITY),
                        number: get(tags::SERIES_NUMBER).parse().ok(),
                        description: get(tags::SERIES_DESCRIPTION),
                        files: Vec::new(),
                    });
                }
                _ => {}
            }
            // A record of a patient can name a file too (retired).
            let id = file_id(&record.data).or_else(|| {
                let shared = self.by_offset.get(&record.shared)?;
                file_id(&self.list[*shared].data)
            });
            if let Some(id) = id {
                let location = listing.find(&id);
                if let Location::Found(path) = &location {
                    named.insert(path.clone());
                }
                let file = ListedFile {
                    record_type: record.kind.clone(),
                    sop_class_uid: get(tags::REFERENCED_SOP_CLASS_UID_IN_FILE),
                    sop_instance_uid: get(tags::REFERENCED_SOP_INSTANCE_UID_IN_FILE),
                    transfer_syntax_uid: get(tags::REFERENCED_TRANSFER_SYNTAX_UID_IN_FILE),
                    instance_number: get(tags::INSTANCE_NUMBER).parse().ok(),
                    location,
                };
                if place.patient.is_none() {
                    out.others.push(file);
                } else {
                    series(&mut out.patients, &mut place).files.push(file);
                }
            }
            // The next record beside this one uses the same made-up levels.
            if let Some(above) = parents[at].and_then(|p| around[p].as_mut()) {
                if record.kind != "STUDY" {
                    above.study = above.study.or(place.study);
                }
                if record.kind != "STUDY" && record.kind != "SERIES" {
                    above.series = above.series.or(place.series);
                }
            }
            around[at] = Some(place);
        }
        for path in listing.files.values().flatten() {
            asked(go_on)?;
            if !named.contains(path) && looks_like_dicom(path) {
                out.unlisted.push(path.clone());
            }
        }
        let studies = out.patients.iter_mut().flat_map(|p| &mut p.studies);
        // Ours say it themselves. Others may have made up a date too.
        for study in studies.filter(|s| !self.ours && !s.date.is_empty()) {
            asked(go_on)?;
            let mut files = study.series.iter().flat_map(|s| &s.files);
            let first = files.find_map(|f| match &f.location {
                Location::Found(path) => Some(path),
                _ => None,
            });
            if first
                .and_then(|p| study_date(p))
                .is_some_and(|d| d.is_empty())
            {
                study.date.clear();
            }
        }
        out.unlisted.sort();
        for problem in self.problems.iter().chain(&listing.problems) {
            match out.problems.iter_mut().find(|(p, _)| p == problem) {
                Some((_, n)) => *n += 1,
                None => out.problems.push((*problem, 1)),
            }
        }
        Ok(out)
    }
}

/// The name of the file, with a backslash between its parts.
fn file_id(data: &Obj) -> Option<String> {
    let element = data.get(tags::REFERENCED_FILE_ID)?;
    let id = element.to_multi_str().ok()?.join("\\");
    (!id.trim_matches(['\0', ' ']).is_empty()).then_some(id)
}

// These make the levels that are missing above a record.

fn patient<'a>(patients: &'a mut Vec<Patient>, place: &mut Around) -> &'a mut Patient {
    let at = *place.patient.get_or_insert_with(|| {
        patients.push(Patient::default());
        patients.len() - 1
    });
    &mut patients[at]
}

fn study<'a>(patients: &'a mut Vec<Patient>, place: &mut Around) -> &'a mut Study {
    let studies = &mut patient(patients, place).studies;
    let at = *place.study.get_or_insert_with(|| {
        studies.push(Study::default());
        studies.len() - 1
    });
    &mut studies[at]
}

fn series<'a>(patients: &'a mut Vec<Patient>, place: &mut Around) -> &'a mut Series {
    let all = &mut study(patients, place).series;
    let at = *place.series.get_or_insert_with(|| {
        all.push(Series::default());
        all.len() - 1
    });
    &mut all[at]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_lead_elsewhere_are_refused() {
        for id in [
            "..\\SECRET",
            "DICOM\\..\\..\\SECRET",
            "DICOM\\..",
            ".\\A",
            ". .\\A",
            ".. \\A",
            "...\\A",
            "\\DICOM\\A",
            "\\\\SERVER\\SHARE\\A",
            "/etc/passwd",
            "../A",
            "C:\\A",
            "C:A",
            "A\\B:STREAM",
            "\\\\?\\C:\\A",
            "\\\\.\\PIPE\\A",
            "A\\\\B",
            "A\\",
            "NUL",
            "nul",
            "A\\CON",
            "A\\con.txt",
            "A\\CON .TXT",
            "AUX.",
            "PRN;1",
            "COM1",
            "LPT9.DCM",
            "COM0",
            "COM\u{b9}",
            "CONIN$",
            "CONOUT$",
            "A\0B",
            "A\nB",
            "A*",
            "A?",
            ";1",
            "",
        ] {
            assert_eq!(parts(id), None, "{id:?}");
        }
    }

    #[test]
    fn names_that_are_fine() {
        for (id, expected) in [
            ("DICOM\\P1\\I1", vec!["DICOM", "P1", "I1"]),
            ("dicom/p1/i1.dcm ", vec!["dicom", "p1", "i1.dcm"]),
            ("COM10", vec!["COM10"]),
            ("CONTROL", vec!["CONTROL"]),
            ("A\\I1.;1", vec!["A", "I1.;1"]),
            ("COMA\\LPT", vec!["COMA", "LPT"]),
        ] {
            assert_eq!(parts(id), Some(expected), "{id:?}");
        }
        for name in ["im1", "IM1.", "Im1;1", "IM1.;1"] {
            assert_eq!(normal(name), "IM1");
        }
        assert_eq!(normal("IM1.DCM;12"), "IM1.DCM");
        assert_eq!(normal("A;B"), "A;B");
    }
}
