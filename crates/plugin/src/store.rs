//! The installed plug-ins. Each package lies as it came in a folder of the library, named by its
//! hash. What the user has decided about it is in a file of this computer, because others may
//! be able to write into the library: a package that nobody has agreed to here is never read,
//! and one that was exchanged has another hash.

use crate::package::{LARGEST, hash};
use crate::{Package, PackageError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const LONGEST_LIST: u64 = 4 << 20;
/// Of those in the library that are listed.
const MOST: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// SHA-256 of the package, and its name in the folder.
    pub hash: String,
    /// Of the plug-in, for the list when the package is damaged.
    pub title: String,
    pub on: bool,
    /// The user has allowed that it sees the name and ID of patients.
    #[serde(default)]
    pub patient: bool,
    /// Seconds since 1970.
    pub installed: i64,
    /// What went wrong the last time, if the last run did not end well.
    #[serde(default)]
    pub error: Option<String>,
}

pub struct Installed {
    pub entry: Entry,
    /// The user has agreed to it on this computer. Otherwise it only lies in the library.
    pub agreed: bool,
    /// Or why it cannot be used.
    pub package: Result<Package, String>,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Package(#[from] PackageError),
    #[error("The folder of the plug-ins cannot be used: {0}")]
    Folder(io::ErrorKind),
    #[error("The list of the plug-ins cannot be written.")]
    List,
}

fn folder(e: &io::Error) -> StoreError {
    StoreError::Folder(e.kind())
}

type Decisions = BTreeMap<String, Entry>;

/// A damaged file is as good as none: then the user is asked again.
fn decisions(at: &Path) -> io::Result<Decisions> {
    let list = match read(at, LONGEST_LIST) {
        Ok(list) => list,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Decisions::new()),
        Err(e) => return Err(e),
    };
    let entries: Vec<Entry> = serde_json::from_slice(&list).unwrap_or_default();
    Ok(entries.into_iter().map(|e| (e.hash.clone(), e)).collect())
}

/// The names of the packages in the library.
fn packages(folder: &Path) -> io::Result<Vec<String>> {
    let files = match fs::read_dir(folder) {
        Ok(files) => files,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let is_hash = |h: &str| {
        let digit = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
        h.len() == 64 && h.bytes().all(digit)
    };
    let mut all = Vec::new();
    for file in files {
        let name = file?.file_name();
        let hash = name.to_str().and_then(|n| n.strip_suffix(".vplug"));
        all.extend(hash.filter(|h| is_hash(h)).map(str::to_owned));
    }
    all.sort();
    Ok(all)
}

/// Reads and writes files, so not for the thread of a window.
pub struct Store {
    folder: PathBuf,
    /// The file of this computer.
    decisions: PathBuf,
    pub plugins: Vec<Installed>,
}

impl Store {
    /// Reads and checks everything that the user has agreed to on this computer. `at` is in the
    /// library, and is empty when it does not exist. `on_computer` is a file that only this
    /// user can write.
    pub fn open(at: &Path, on_computer: &Path) -> Result<Self, StoreError> {
        let mut known = decisions(on_computer).map_err(|e| folder(&e))?;
        let all = packages(at).map_err(|e| folder(&e))?;
        let (agreed, others): (Vec<_>, Vec<_>) =
            all.into_iter().partition(|h| known.contains_key(h));
        let load = |entry: Entry| {
            let bytes = read(&file(at, &entry.hash), LARGEST);
            let package = match bytes {
                Err(e) => Err(format!("Its file cannot be read: {}.", e.kind())),
                Ok(bytes) if hash(&bytes) != entry.hash => {
                    Err("Its file has changed since it was installed.".into())
                }
                Ok(bytes) => Package::read(&bytes).map_err(|e| format!("Not usable: {e}.")),
            };
            Installed {
                entry,
                agreed: true,
                package,
            }
        };
        let agreed = agreed.iter().filter_map(|h| known.remove(h));
        let mut agreed: Vec<Entry> = agreed.collect();
        agreed.sort_by_key(|e| e.installed);
        let mut plugins: Vec<Installed> = agreed.into_iter().map(load).collect();
        plugins.extend(others.into_iter().take(MOST).map(|hash| Installed {
            entry: Entry {
                hash,
                title: "A plug-in in this library".into(),
                on: false,
                patient: false,
                installed: 0,
                error: None,
            },
            agreed: false,
            package: Err("Nobody has agreed to it on this computer.".into()),
        }));
        Ok(Self {
            folder: at.to_owned(),
            decisions: on_computer.to_owned(),
            plugins,
        })
    }

    /// Where the package with this hash lies.
    pub fn file(&self, hash: &str) -> PathBuf {
        file(&self.folder, hash)
    }

    pub fn get(&self, hash: &str) -> Option<&Installed> {
        self.plugins.iter().find(|p| p.entry.hash == hash)
    }

    /// The installed one that this one would replace.
    pub fn same_id(&self, id: &str) -> Option<&Installed> {
        let same = |p: &&Installed| p.package.as_ref().is_ok_and(|q| q.manifest.id == id);
        self.plugins.iter().find(same)
    }

    /// Installs a package that the user has seen and agreed to, and switches it on. `patient`
    /// is what the user has allowed.
    pub fn install(&mut self, bytes: &[u8], patient: bool, now: i64) -> Result<(), StoreError> {
        let package = Package::read(bytes)?;
        let entry = Entry {
            hash: package.hash.clone(),
            title: package.manifest.title(),
            on: true,
            patient: patient && package.manifest.patient,
            installed: now,
            error: None,
        };
        fs::create_dir_all(&self.folder).map_err(|e| folder(&e))?;
        write(&file(&self.folder, &entry.hash), bytes).map_err(|e| folder(&e))?;
        let old = self.same_id(&package.manifest.id);
        let old = old.map(|p| p.entry.hash.clone());
        self.decide(|all| {
            if let Some(old) = &old {
                all.remove(old);
            }
            all.insert(entry.hash.clone(), entry.clone());
        })?;
        let is_old =
            |p: &Installed| Some(&p.entry.hash) == old.as_ref() || p.entry.hash == entry.hash;
        self.plugins.retain(|p| !is_old(p));
        if let Some(old) = old.filter(|o| *o != entry.hash) {
            // Nobody has agreed to it any more, so it does no harm when this fails.
            let _ = fs::remove_file(file(&self.folder, &old));
        }
        self.plugins.push(Installed {
            entry,
            agreed: true,
            package: Ok(package),
        });
        Ok(())
    }

    pub fn remove(&mut self, hash: &str) -> Result<(), StoreError> {
        self.decide(|all| drop(all.remove(hash)))?;
        self.plugins.retain(|p| p.entry.hash != hash);
        match fs::remove_file(file(&self.folder, hash)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(folder(&e)),
            _ => Ok(()),
        }
    }

    /// Changes what is noted about one, such as whether it is on.
    pub fn change(
        &mut self,
        hash: &str,
        change: impl FnOnce(&mut Entry),
    ) -> Result<(), StoreError> {
        let found = self
            .plugins
            .iter_mut()
            .find(|p| p.agreed && p.entry.hash == hash);
        let Some(found) = found else {
            return Ok(());
        };
        let mut entry = found.entry.clone();
        change(&mut entry);
        entry.hash = hash.to_owned();
        if entry == found.entry {
            return Ok(());
        }
        found.entry = entry.clone();
        self.decide(|all| drop(all.insert(hash.to_owned(), entry)))
    }

    /// The file can also be written by a program with another library, so it is read again.
    fn decide(&self, change: impl FnOnce(&mut Decisions)) -> Result<(), StoreError> {
        let mut all = decisions(&self.decisions).map_err(|e| folder(&e))?;
        change(&mut all);
        let all: Vec<Entry> = all.into_values().collect();
        let text = serde_json::to_vec_pretty(&all).map_err(|_| StoreError::List)?;
        if let Some(parent) = self.decisions.parent() {
            fs::create_dir_all(parent).map_err(|e| folder(&e))?;
        }
        write(&self.decisions, &text).map_err(|e| folder(&e))
    }
}

fn file(folder: &Path, hash: &str) -> PathBuf {
    folder.join(format!("{hash}.vplug"))
}

/// Not more than so many bytes, whatever the file says about its size.
fn read(path: &Path, largest: u64) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut file = fs::File::open(path)?.take(largest + 1);
    file.read_to_end(&mut out)?;
    match out.len() as u64 > largest {
        true => Err(io::ErrorKind::FileTooLarge.into()),
        false => Ok(out),
    }
}

/// A package that the user has chosen, not longer than one can be.
pub fn read_file(path: &Path) -> io::Result<Vec<u8>> {
    read(path, LARGEST)
}

/// Another program finds the old file or the whole new one.
fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let new = path.with_extension("new");
    let mut file = fs::File::create(&new)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(new, path)
}
