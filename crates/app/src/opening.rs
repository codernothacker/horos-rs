//! The way from paths that the program was started with to the study in them.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use viewer_engine::{DicomSource, FrameSource as _};
use viewer_library::{Library, StudyId};
use viewer_types::FrameRef;

/// For files that were in the library already. Then the study list is shown.
const LONGEST: Duration = Duration::from_secs(5);

/// The study that all files are of, or None for several or none. `known` are those that the
/// import has added something to. Files in `failed` are not in the library.
pub fn only_study(
    library: &Library,
    paths: &[PathBuf],
    known: &[StudyId],
    failed: &BTreeSet<PathBuf>,
) -> Option<StudyId> {
    let until = Instant::now() + LONGEST;
    let mut studies: BTreeSet<i64> = known.iter().map(|s| s.0).collect();
    let mut uids = BTreeSet::new();
    let mut waiting: Vec<PathBuf> = paths.to_vec();
    while let Some(path) = waiting.pop() {
        if Instant::now() > until {
            return None;
        }
        if let Ok(folder) = path.read_dir() {
            // Without links, which could lead round in circles.
            let entries = folder.flatten();
            let entries = entries.filter(|e| e.file_type().is_ok_and(|t| !t.is_symlink()));
            waiting.extend(entries.map(|e| e.path()));
        } else if !failed.contains(&path)
            && let Some(uid) = study_uid(&path)
            && uids.insert(uid.clone())
        {
            // Several when different patients have the same UID. The user has to choose then.
            let found = library.studies_by_study_instance_uid(&uid).ok()?;
            studies.extend(found.iter().map(|s| s.id.0));
        }
    }
    // Merged ones are opened as they are shown.
    let studies: BTreeSet<i64> = studies
        .into_iter()
        .map(|s| library.shown_in(StudyId(s)).0)
        .collect();
    let mut studies = studies.into_iter();
    let first = studies.next().map(StudyId);
    first.filter(|_| studies.next().is_none())
}

fn study_uid(path: &Path) -> Option<String> {
    let file = FrameRef {
        path: path.to_owned(),
        frame: 0,
    };
    DicomSource::default()
        .header(&file)
        .ok()?
        .file
        .study_uid
        .clone()
}
