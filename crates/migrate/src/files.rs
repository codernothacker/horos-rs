//! From the paths in the database to files in the folder.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use viewer_dicom_core::DicomFile;

use crate::error::{Error, Result};
use crate::folder::{Folder, Lookup};
use crate::report::*;
use crate::source::{Place, Source};

/// Files in one folder of `DATABASE.noindex`. A hidden setting of Horos can change it.
const FOLDER_SIZE: u32 = 10_000;
const IMAGES: &str = "DATABASE.noindex";

/// The files of a database, each once.
pub(crate) struct Files {
    pub paths: Vec<PathBuf>,
    /// For each image of the database, the place in `paths`.
    pub of_image: Vec<Option<usize>>,
    pub bytes: u64,
    pub tally: FileTally,
    pub strays: Strays,
    /// Looks for other files, such as reports.
    pub base: Folder,
}

enum Found {
    File(PathBuf, u64),
    Problem(IssueKind),
}

pub(crate) fn has_uid(path: &Path, uid: &str) -> bool {
    !uid.is_empty() && header_uid(path).as_deref() == Some(uid)
}

pub(crate) fn header_uid(path: &Path) -> Option<String> {
    let path = path.to_owned();
    let open = move || {
        DicomFile::open(&path)
            .ok()?
            .metadata()
            .sop_instance_uid
            .clone()
    };
    // A fault in a parser must not end the import.
    let uid = std::panic::catch_unwind(open).ok().flatten()?;
    let uid = uid.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    (!uid.is_empty()).then(|| uid.to_owned())
}

struct Finder<'a> {
    data: &'a Folder,
    /// Numbered folders of `DATABASE.noindex`.
    numbered: Vec<String>,
}

impl Finder<'_> {
    fn find(&self, place: &Place, uid: &str) -> Found {
        match place {
            Place::Number(n) => self.in_database(*n, &format!("{n}.dcm"), uid),
            Place::Path(path) if path.starts_with('/') => self.full(path, uid),
            Place::Path(name) => {
                if name.contains(['/', '\\', '\0']) || matches!(&**name, "." | "..") {
                    return Found::Problem(IssueKind::FileOutside);
                }
                // As `completePathForLocalPath` in `DicomImage.m`: the number that the name
                // begins with, or 0.
                let digits = name.bytes().take_while(u8::is_ascii_digit).count();
                self.in_database(name[..digits].parse().unwrap_or(0), name, uid)
            }
            Place::None => Found::Problem(IssueKind::NoPath),
        }
    }

    fn in_database(&self, number: u32, name: &str, uid: &str) -> Found {
        let folder = (u64::from(number / FOLDER_SIZE) + 1) * u64::from(FOLDER_SIZE);
        let usual = self.data.find(&[IMAGES, &folder.to_string(), name]);
        if usual != Lookup::Missing {
            return found(usual);
        }
        // Folders of another size. The number is not enough to be sure of the file.
        for folder in &self.numbered {
            if let Lookup::File { path, size } = self.data.find(&[IMAGES, folder, name])
                && has_uid(&path, uid)
            {
                return Found::File(path, size);
            }
        }
        found(Lookup::Missing)
    }

    /// The path is of the Mac. It can lead into this folder, or to a file that was indexed
    /// where it is. Only the UID tells them from files of another database.
    fn full(&self, path: &str, uid: &str) -> Found {
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        if let Some(at) = parts.iter().rposition(|p| *p == IMAGES) {
            let there = self.data.find(&parts[at..]);
            if let Lookup::File { path, size } = there
                && has_uid(&path, uid)
            {
                return Found::File(path, size);
            }
        }
        Found::Problem(IssueKind::FileOutside)
    }
}

fn found(lookup: Lookup) -> Found {
    Found::Problem(match lookup {
        Lookup::File { path, size } => return Found::File(path, size),
        Lookup::Missing | Lookup::Dir(_) => IssueKind::FileMissing,
        Lookup::Outside => IssueKind::FileOutside,
        Lookup::Unreadable(kind) => IssueKind::FileUnreadable(kind),
    })
}

fn name(place: &Place) -> PathBuf {
    match place {
        Place::Number(n) => format!("{n}.dcm").into(),
        Place::Path(p) => p.to_string().into(),
        Place::None => PathBuf::new(),
    }
}

impl Files {
    pub fn find(
        source: &Source,
        issues: &mut Issues,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<Self> {
        let open = |p: &Path| Folder::new(p).map_err(Error::io("open the folder"));
        let data = open(&source.data)?;
        let base = open(&source.base)?;
        let numbered = match data.find(&[IMAGES]) {
            Lookup::Dir(dir) => data.list(&dir).unwrap_or_default(),
            _ => Vec::new(),
        };
        let numbered = numbered.into_iter().map(|e| e.0);
        let finder = Finder {
            data: &data,
            numbered: numbered
                .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                .collect(),
        };
        let images = &source.tables.images;
        let mut files = Self {
            paths: Vec::new(),
            of_image: Vec::with_capacity(images.len()),
            bytes: 0,
            tally: FileTally::default(),
            strays: Strays::default(),
            base,
        };
        let mut places: HashMap<&Place, Option<usize>> = HashMap::new();
        let mut known: HashMap<PathBuf, usize> = HashMap::new();
        for (done, image) in images.iter().enumerate() {
            if done % 1000 == 0 {
                if cancel.load(Ordering::Relaxed) {
                    return Err(Error::Cancelled);
                }
                progress(Progress {
                    phase: Phase::Finding,
                    done: done as u64,
                    total: images.len() as u64,
                });
            }
            if image.place != Place::None
                && let Some(index) = places.get(&image.place)
            {
                files.of_image.push(*index);
                continue;
            }
            let index = match finder.find(&image.place, &image.sop_uid) {
                Found::File(path, size) => {
                    let next = files.paths.len();
                    let index = *known.entry(path.clone()).or_insert(next);
                    if index == next {
                        files.paths.push(path);
                        files.bytes += size;
                        files.tally.found += 1;
                    }
                    Some(index)
                }
                Found::Problem(kind) => {
                    files.tally.found += 1;
                    match kind {
                        IssueKind::FileMissing => files.tally.missing += 1,
                        IssueKind::FileOutside => files.tally.outside += 1,
                        IssueKind::NoPath => files.tally.no_path += 1,
                        _ => files.tally.unreadable += 1,
                    }
                    issues.add_path(kind, name(&image.place));
                    None
                }
            };
            places.insert(&image.place, index);
            files.of_image.push(index);
        }
        let named: HashSet<&Path> = files.paths.iter().map(PathBuf::as_path).collect();
        let below = data.files_below(&[IMAGES], 3);
        let count = |parts: &str| data.files_below(&[parts], 8).len() as u64;
        files.strays = Strays {
            images: below
                .iter()
                .filter(|p| !named.contains(p.as_path()))
                .count() as u64,
            waiting: count("INCOMING.noindex")
                + count("TOBEINDEXED.noindex")
                + count("DECOMPRESSION.noindex"),
            refused: count("NOT READABLE"),
            // Counted with the reports.
            reports: 0,
        };
        Ok(files)
    }
}

/// Counts what is in the source and has no place in the library.
pub(crate) fn not_taken(source: &Source, base: &Folder) -> Vec<(NotTaken, u64)> {
    use crate::source::StudyText as T;
    let tables = &source.tables;
    let filled = |t: Option<&str>| t.is_some_and(|t| !t.is_empty());
    let studies = |has: &dyn Fn(&crate::source::Study) -> bool| {
        tables.studies.iter().filter(|s| has(s)).count() as u64
    };
    let files = |folder: &str| base.files_below(&[folder], 4).len() as u64;
    let more = [T::Comment2, T::Comment3, T::Comment4];
    let of_studies = tables.studies.iter();
    let of_studies = of_studies.map(|s| more.iter().filter(|t| filled(s.text(**t))).count());
    let of_series = tables.series.iter().flat_map(|s| &s.more_comments);
    let of_series = of_series.filter(|c| !c.is_empty()).count();
    // The comment of an ROI file is the UID of its image.
    let is_own =
        |i: &crate::source::Image| i.series.is_some_and(|s| tables.series[s].is_internal());
    let comments = tables.images.iter().filter(|i| !is_own(i));
    let states = tables.series.iter().filter(|s| s.state.unwrap_or(0) != 0);
    let states = states.count() + tables.images.iter().filter(|i| i.has_state).count();
    let all = [
        (NotTaken::DateAdded, studies(&|s| s.date_added.is_some())),
        (NotTaken::DateOpened, studies(&|s| s.date_opened.is_some())),
        (
            NotTaken::MoreComments,
            (of_studies.sum::<usize>() + of_series) as u64,
        ),
        (
            NotTaken::ImageComments,
            comments.map(|i| u64::from(i.comments)).sum(),
        ),
        (NotTaken::SeriesStates, states as u64),
        (
            NotTaken::ViewSettings,
            tables.series.iter().filter(|s| s.has_view).count() as u64,
        ),
        (NotTaken::WindowStates, studies(&|s| s.has_window_state)),
        (
            NotTaken::Dictations,
            studies(&|s| filled(s.text(T::DictateUrl))),
        ),
        (NotTaken::ThreeDStates, files("3DSTATE")),
        (
            NotTaken::Templates,
            files("HTML_TEMPLATES") + files("PAGES TEMPLATES") + files("WORD TEMPLATES"),
        ),
        (NotTaken::LogEntries, tables.log_entries),
    ];
    all.into_iter().filter(|(_, n)| *n > 0).collect()
}
