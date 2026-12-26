//! Files for a message, in a folder of their own that is removed later.

use crate::pacs::export::{self, Order, Remark};
use crate::roi::copies::Wanted;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::thread;
use std::time::{Duration, SystemTime};
use viewer_deid::Profile;
use viewer_library::{Library, StudyId};
use viewer_pacs::PatientKey;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// Whatever is older is removed. A mail program may read the files only when it sends them.
const STAYS: Duration = Duration::from_secs(24 * 3600);
/// Between two looks for old files.
const AGAIN: Duration = Duration::from_secs(600);
/// Many mail servers take no more.
pub const LARGE: u64 = 20_000_000;
/// More pictures than that go into a zip file.
const SINGLE: usize = 10;

/// What is attached.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prepared {
    /// With nothing else in it.
    pub folder: PathBuf,
    pub files: Vec<PathBuf>,
    pub bytes: u64,
    /// "2 studies, 12 files".
    pub what: String,
    /// The patient is named in the files.
    pub identified: bool,
    /// Whom the files name, when they are whole studies with patient data.
    pub patients: usize,
    /// What a person has to look at.
    pub warnings: Vec<String>,
}

/// In the folder for temporary files of this user.
fn root() -> PathBuf {
    std::env::temp_dir().join("viewer-mail")
}

/// A new one with a name that nobody can guess.
pub fn new_folder() -> Result<PathBuf, String> {
    let made = fs::create_dir_all(root()).and_then(|()| {
        let folder = tempfile::Builder::new().prefix("m-").tempdir_in(root())?;
        Ok(folder.keep())
    });
    made.map_err(|e| format!("no folder can be made for the files: {}", e.kind()))
}

/// Only what [`new_folder`] has made.
pub fn remove(folder: &Path) {
    if folder.parent() == Some(&root()) {
        let _ = fs::remove_dir_all(folder);
    }
}

/// What earlier messages have left.
pub fn clean() {
    clean_in(&root(), SystemTime::now());
}

/// Now, and again and again while the program runs.
pub fn keep_clean() {
    static ONE: Once = Once::new();
    ONE.call_once(|| {
        // It ends with the program, which does not wait for it.
        let _ = thread::Builder::new().name("mail-clean".into()).spawn(|| {
            loop {
                clean();
                thread::sleep(AGAIN);
            }
        });
    });
}

/// The day for these files begins now.
pub fn begin_day(folder: &Path) {
    // A folder has the time of the last change in it.
    let _ = tempfile::NamedTempFile::new_in(folder);
}

fn clean_in(root: &Path, now: SystemTime) {
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let changed = entry.metadata().and_then(|m| m.modified());
        let age = changed.ok().and_then(|t| now.duration_since(t).ok());
        let ours = entry.file_name().to_string_lossy().starts_with("m-");
        // Links are not followed.
        let folder = entry.file_type().is_ok_and(|t| t.is_dir());
        if ours && folder && age.is_some_and(|a| a >= STAYS) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Everything in `folder`, by names relative to it.
fn files_in(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut waiting = vec![folder.to_owned()];
    while let Some(folder) = waiting.pop() {
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                waiting.push(entry.path());
            } else {
                out.push(entry.path());
            }
        }
    }
    out.sort();
    Ok(out)
}

const STOPPED: &str = "Stopped.";

fn failed(e: &io::Error) -> String {
    // Without the path, which may name a patient.
    format!("The files cannot be written: {}", e.kind())
}

/// Puts these files into a zip file. `progress` says whether to go on.
fn pack(
    target: &Path,
    files: &[(PathBuf, String)],
    progress: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<(), String> {
    let mut write = || -> io::Result<bool> {
        let mut zip = ZipWriter::new(File::create_new(target)?);
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .large_file(true);
        for (i, (path, name)) in files.iter().enumerate() {
            if !progress(i, files.len()) {
                return Ok(false);
            }
            zip.start_file(name.as_str(), options)?;
            io::copy(&mut File::open(path)?, &mut zip)?;
        }
        zip.finish()?.flush()?;
        Ok(true)
    };
    match write() {
        Ok(true) => Ok(()),
        Ok(false) => Err(STOPPED.into()),
        Err(e) => Err(failed(&e)),
    }
}

fn finish(mut out: Prepared) -> Prepared {
    let size = |p: &PathBuf| fs::metadata(p).map_or(0, |m| m.len());
    out.bytes = out.files.iter().map(size).sum();
    if out.bytes > LARGE {
        let text = "This is large for an e-mail. Many mail servers refuse more than 20 MB.";
        out.warnings.push(text.into());
    }
    out
}

/// The studies as a zip file: de-identified copies, or the files as they are.
pub fn studies(
    library: &Library,
    studies: &[StudyId],
    identified: bool,
    mut progress: impl FnMut(usize, usize) -> bool,
) -> Result<Prepared, String> {
    let _held = library.hold_files();
    let folder = new_folder()?;
    let made = match identified {
        true => as_they_are(library, studies, &folder, &mut progress),
        false => copies(library, studies, &folder, &mut progress),
    };
    made.inspect_err(|_| remove(&folder)).map(finish)
}

fn as_they_are(
    library: &Library,
    studies: &[StudyId],
    folder: &Path,
    progress: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Prepared, String> {
    let mut files = Vec::new();
    let mut patients: Vec<PatientKey> = Vec::new();
    let mut parts = BTreeSet::new();
    for (n, study) in studies.iter().enumerate() {
        let found = library.study_files(*study);
        let found = found.map_err(|e| format!("A study cannot be read: {e}"))?;
        for (i, file) in found.into_iter().enumerate() {
            // Studies that somebody has joined can be of different patients.
            if parts.insert(file.study) {
                let part = library.separate_study(file.study);
                let part = part.map_err(|e| format!("A study cannot be read: {e}"))?;
                let who = part.as_ref().map(PatientKey::from);
                let new = |p: &PatientKey| !patients.iter().any(|o| o.is_same(p));
                patients.extend(who.filter(new));
            }
            let name = format!("study{:03}/{:05}.dcm", n + 1, i + 1);
            files.push((file.path, name));
        }
    }
    if files.is_empty() {
        return Err("There are no files.".into());
    }
    let target = folder.join("DICOM study with patient data.zip");
    pack(&target, &files, progress)?;
    Ok(Prepared {
        folder: folder.into(),
        files: vec![target],
        what: about(studies.len(), files.len()),
        identified: true,
        warnings: match patients.len() {
            0 | 1 => Vec::new(),
            n => vec![format!(
                "The files are of {n} different patients. Whoever gets the message sees all of them."
            )],
        },
        patients: patients.len(),
        ..Prepared::default()
    })
}

fn about(studies: usize, files: usize) -> String {
    use crate::pacs::widgets::count;
    let studies = count(studies, "study", "studies");
    format!("{studies}, {} in a zip file", count(files, "file", "files"))
}

fn copies(
    library: &Library,
    studies: &[StudyId],
    folder: &Path,
    progress: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Prepared, String> {
    let order = Order {
        studies: studies.to_vec(),
        profile: Profile::default(),
        // Texts of ROIs can name somebody.
        rois: Wanted::default(),
        folder: folder.into(),
        mapping: None,
        names: Default::default(),
    };
    let outcome = export::run(library, &order, |done, all| {
        progress(done as usize, all as usize)
    });
    if let Some(why) = outcome.stopped {
        return Err(why);
    }
    let made = outcome.folder.ok_or("Nothing was written.")?;
    let files = files_in(&made).map_err(|e| failed(&e))?;
    if files.is_empty() {
        return Err("Nothing in this study can be sent without patient data.".into());
    }
    let named: Vec<_> = files
        .into_iter()
        .map(|path| {
            let name = path.strip_prefix(&made).unwrap_or(&path);
            let name = name.to_string_lossy().replace('\\', "/");
            (path, name)
        })
        .collect();
    let target = folder.join("DICOM study.zip");
    pack(&target, &named, progress)?;
    // Only the zip file is left.
    fs::remove_dir_all(&made).map_err(|e| failed(&e))?;

    let mut texts: BTreeMap<String, usize> = BTreeMap::new();
    let mut left_out = 0;
    for item in &outcome.items {
        match &item.remark {
            Remark::Look(warnings) => {
                for warning in warnings {
                    *texts.entry(warning.to_string()).or_default() += 1;
                }
            }
            Remark::LeftOut(_) => left_out += 1,
        }
    }
    use crate::pacs::widgets::count;
    let texts = texts.into_iter();
    let mut warnings: Vec<_> = texts
        .map(|(text, n)| format!("{}: {text}.", count(n, "file", "files")))
        .collect();
    if left_out > 0 {
        let files = count(left_out, "file was", "files were");
        let why = "because patient data cannot be removed from them";
        warnings.push(format!("{files} left out, {why}."));
    }
    Ok(Prepared {
        folder: folder.into(),
        files: vec![target],
        what: about(studies.len(), named.len()),
        identified: false,
        warnings,
        ..Prepared::default()
    })
}

/// Pictures that are in `folder` already. Many of them are put into a zip file.
pub fn pictures(
    folder: &Path,
    identified: bool,
    missing: usize,
    mut progress: impl FnMut(usize, usize) -> bool,
) -> Result<Prepared, String> {
    let mut files = files_in(folder).map_err(|e| failed(&e))?;
    let number = files.len();
    if number == 0 {
        return Err("There are no pictures.".into());
    }
    if number > SINGLE {
        let named: Vec<_> = files
            .iter()
            .map(|path| {
                let name = path.strip_prefix(folder).unwrap_or(path);
                (path.clone(), name.to_string_lossy().replace('\\', "/"))
            })
            .collect();
        let target = folder.join("Pictures.zip");
        pack(&target, &named, &mut progress)?;
        files = vec![target];
    }
    use crate::pacs::widgets::count;
    let mut warnings = Vec::new();
    if missing > 0 {
        let images = count(missing, "image", "images");
        warnings.push(format!(
            "{images} could not be read. Their pictures say so."
        ));
    }
    Ok(finish(Prepared {
        folder: folder.into(),
        files,
        what: count(number, "picture", "pictures"),
        identified,
        warnings,
        ..Prepared::default()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_old_folders_of_our_own_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["m-1", "other"] {
            fs::create_dir(dir.path().join(name)).unwrap();
            fs::write(dir.path().join(name).join("a"), "a").unwrap();
        }
        fs::write(dir.path().join("m-file"), "a").unwrap();
        let count = || fs::read_dir(dir.path()).unwrap().count();
        let now = SystemTime::now();
        clean_in(dir.path(), now + STAYS / 2);
        assert_eq!(count(), 3);
        clean_in(dir.path(), now + STAYS * 2);
        assert_eq!(count(), 2);
        assert!(!dir.path().join("m-1").exists());
        // Never something else, whatever is asked for.
        remove(dir.path());
        assert!(dir.path().exists());
    }

    #[test]
    fn the_day_begins_when_the_files_are_handed_over() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("m-1");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("a"), "a").unwrap();
        let time = || fs::metadata(&folder).unwrap().modified().unwrap();
        let made = time();
        thread::sleep(Duration::from_millis(1100));
        begin_day(&folder);
        assert!(time() > made);
        assert_eq!(files_in(&folder).unwrap(), [folder.join("a")]);
        clean_in(dir.path(), made + STAYS);
        assert!(folder.exists());
        clean_in(dir.path(), time() + STAYS);
        assert!(!folder.exists());
    }

    #[test]
    fn many_pictures_become_one_file() {
        let folder = new_folder().unwrap();
        for i in 0..12 {
            fs::write(folder.join(format!("{i:02}.jpg")), [i; 100]).unwrap();
        }
        let made = pictures(&folder, false, 1, |_, _| true).unwrap();
        assert_eq!(made.files, [folder.join("Pictures.zip")]);
        assert_eq!(
            (made.what.as_str(), made.warnings.len()),
            ("12 pictures", 1)
        );
        let mut zip = zip::ZipArchive::new(File::open(&made.files[0]).unwrap()).unwrap();
        assert_eq!(zip.len(), 12);
        let mut bytes = Vec::new();
        io::copy(&mut zip.by_name("07.jpg").unwrap(), &mut bytes).unwrap();
        assert_eq!(bytes, [7; 100]);
        remove(&folder);
        assert!(!folder.exists());
    }
}
