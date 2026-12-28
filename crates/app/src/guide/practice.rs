//! The tour runs in a program of its own, with a library of its own that holds nothing but the
//! made-up studies. So nothing that is done there can reach the user's studies, settings, nodes
//! or printers: that program does not know them.

use super::made_up::{self, Study};
use super::progress;
use crate::settings::{self, Settings};
use crate::tasks::{Message, Tasks};
use std::ffi::OsString;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// In the folders that the tour has made. Without it a folder is never emptied.
const MARK: &str = "viewer-practice-only";
/// How long a new start waits for the one before to be gone.
const WAIT: Duration = Duration::from_secs(15);

/// Beside the folder of a study once that is complete.
const READY: &str = "ready";

/// For [`chosen`], which gets nothing else.
static STUDIES: OnceLock<PathBuf> = OnceLock::new();

pub struct Practice {
    library: PathBuf,
    /// Everything that this program may open lies in there.
    pub studies: PathBuf,
    /// Held while this program uses the folders.
    _lock: File,
}

/// The library for the tour, beside the usual one of the user.
pub fn library() -> Result<PathBuf, String> {
    Ok(settings::computer_folder()?
        .join("Practice")
        .join("Library"))
}

/// Where the studies are made. It is not in the library, which takes no files from itself.
fn studies_beside(library: &Path) -> PathBuf {
    let mut name = library.file_name().unwrap_or_default().to_owned();
    name.push(" - studies");
    library.with_file_name(name)
}

fn is_ours(folder: &Path) -> bool {
    let mut all = std::fs::read_dir(folder).into_iter().flatten();
    folder.join(MARK).is_file() || all.next().is_none()
}

fn empty(folder: &Path) -> std::io::Result<()> {
    if !folder.join(MARK).is_file() {
        return Ok(());
    }
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_name() == MARK {
            continue;
        }
        if entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(entry.path())?;
        } else {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

impl Practice {
    /// Takes the folder. What was in it from the last time goes, unless the program `goes_on`
    /// after a lost graphics device. The keys, the mouse and the look are those of the library
    /// `like`.
    pub fn begin(library: &Path, like: Option<&Path>, goes_on: bool) -> Result<Self, String> {
        let studies = studies_beside(library);
        let failed = |e: std::io::Error| format!("The practice studies cannot be made: {e}");
        for folder in [library, &studies] {
            std::fs::create_dir_all(folder).map_err(failed)?;
            if !is_ours(folder) {
                return Err(format!(
                    "The tour needs an empty folder, and there are files in {}.",
                    folder.display()
                ));
            }
        }
        let mut options = File::options();
        options.write(true).create(true).truncate(false);
        let lock = options.open(library.join(MARK)).map_err(failed)?;
        let began = Instant::now();
        while lock.try_lock().is_err() {
            if began.elapsed() > WAIT {
                return Err("The tour is still open in another window.".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        options.open(studies.join(MARK)).map_err(failed)?;
        if !goes_on {
            empty(library).map_err(failed)?;
            empty(&studies).map_err(failed)?;
            let mut own = like.map_or_else(Settings::default, Settings::load);
            own = own.for_new_library();
            // These could hide what a step is about, or delete the studies.
            own.viewer.controls_hidden = false;
            own.viewer.hide_identity = false;
            own.browser.clean = Default::default();
            own.browser.hide_names = false;
            own.save(library).map_err(failed)?;
        }
        Ok(Self {
            library: library.to_owned(),
            studies,
            _lock: lock,
        })
    }

    /// When all windows are gone. What cannot be deleted now is at the next start.
    pub fn end(self) {
        let _ = empty(&self.library);
        let _ = empty(&self.studies);
    }
}

/// Makes the study unless it is there, on a thread of its own. `then` gets its folder, once.
pub fn make(
    study: Study,
    below: &Path,
    tasks: &Tasks,
    then: fn(Vec<PathBuf>) -> Message,
) -> Result<(), String> {
    let below = below.to_owned();
    tasks.detached("practice-study", move |bus| {
        // Two may want the same one.
        static ONE: parking_lot::Mutex<()> = parking_lot::Mutex::new(());
        let one = ONE.lock();
        let done = below.join(format!("{READY}-{}", study.folder()));
        if !done.exists() {
            let made = made_up::make(study, &below).and_then(|()| std::fs::write(&done, ""));
            if let Err(e) = made {
                let text = format!("The practice study cannot be made: {e}");
                bus.send(then(Vec::new()));
                bus.send(Message::Request(crate::feature::Request::Trouble(text)));
                return;
            }
        }
        drop(one);
        bus.send(then(vec![below.join(study.folder())]));
    })
}

/// In the place of the dialogs of the system, which could lead to files of real patients.
pub fn chosen(tasks: &Tasks) -> Result<(), String> {
    let studies = STUDIES.get().ok_or("There are no practice studies here.")?;
    make(Study::Before, studies, tasks, Message::Picked)
}

/// Before the program begins.
pub fn choose_from(studies: &Path) {
    let _ = STUDIES.set(studies.to_owned());
}

/// Options of this program that the other one needs too.
fn same_graphics(own: impl Iterator<Item = OsString>) -> Vec<OsString> {
    let mut own = own.take_while(|a| a != "--");
    let mut same = Vec::new();
    while let Some(arg) = own.next() {
        if arg == "--software" {
            same.push(arg);
        } else if arg == "--backend" {
            same.push(arg);
            same.extend(own.next());
        }
    }
    same
}

/// Starts the tour beside this program. When it runs already, that one comes to the front.
pub fn start(chapter: Option<&str>, like: &Path) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("The tour could not be started: {e}");
    if let Some(file) = progress::file(false) {
        let mut progress = progress::Progress::load(&file);
        progress.offered = true;
        progress.wanted = chapter.unwrap_or_default().to_owned();
        progress.save(&file);
    }
    let program = std::env::current_exe().map_err(failed)?;
    let mut child = Command::new(program)
        .args(same_graphics(std::env::args_os().skip(1)))
        .arg("--practice")
        .arg(chapter.unwrap_or(super::ALL))
        .arg("--like")
        .arg(like)
        .spawn()
        .map_err(failed)?;
    // Somebody has to take its result, or its number stays in use until this program ends.
    let _ = std::thread::Builder::new()
        .name("tour".into())
        .spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_folders_of_the_tour_are_emptied() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("Library");
        std::fs::create_dir(&library).unwrap();
        std::fs::write(library.join("study.dcm"), "x").unwrap();
        // The folder of somebody else stays as it is.
        assert!(Practice::begin(&library, None, false).is_err());
        assert_eq!(std::fs::read_dir(&library).unwrap().count(), 1);
        assert!(library.join("study.dcm").exists());

        let library = dir.path().join("Practice");
        let practice = Practice::begin(&library, None, false).unwrap();
        std::fs::create_dir(library.join("data")).unwrap();
        std::fs::write(library.join("data/1"), "x").unwrap();
        practice.end();
        assert!(library.join(MARK).exists() && !library.join("data").exists());
        assert_eq!(std::fs::read_dir(&library).unwrap().count(), 1);
        // After a lost device it goes on with what was there.
        let practice = Practice::begin(&library, None, false).unwrap();
        std::fs::write(library.join("1"), "x").unwrap();
        drop(practice);
        drop(Practice::begin(&library, None, true).unwrap());
        assert!(library.join("1").exists());
        drop(Practice::begin(&library, None, false).unwrap());
        assert!(!library.join("1").exists());
    }

    #[test]
    fn the_keys_are_those_of_the_user_and_the_nodes_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let mut own = Settings::default();
        own.keys.as_in_horos();
        own.pacs.on_demand = vec![1];
        own.save(&real).unwrap();
        let library = dir.path().join("Practice");
        let _practice = Practice::begin(&library, Some(&real), false).unwrap();
        let used = Settings::load(&library);
        assert_eq!(used.keys, own.keys);
        assert_eq!(used.pacs, Default::default());
        assert_eq!(Settings::load(&real), own);
    }

    #[test]
    fn the_other_program_uses_the_same_graphics() {
        let own = ["a.dcm", "--backend", "dx12", "--import", "x", "--software"];
        let same = same_graphics(own.map(OsString::from).into_iter());
        assert_eq!(same, ["--backend", "dx12", "--software"]);
        let own = ["--", "--software"].map(OsString::from);
        assert!(same_graphics(own.into_iter()).is_empty());
    }
}
