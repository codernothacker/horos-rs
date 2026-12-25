//! The installed plug-ins, in a folder of their own: each package as it came, named by its
//! hash, and a list with what the user has decided.

use crate::package::{LARGEST, hash};
use crate::{Package, PackageError};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const LIST: &str = "installed.json";
const LONGEST_LIST: u64 = 4 << 20;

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
    /// Or why it cannot be used.
    pub package: Result<Package, String>,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Package(#[from] PackageError),
    #[error("The folder of the plug-ins cannot be used: {0}")]
    Folder(io::ErrorKind),
    #[error("The list of the plug-ins is damaged.")]
    List,
}

fn folder(e: &io::Error) -> StoreError {
    StoreError::Folder(e.kind())
}

/// Reads and writes files, so not for the thread of a window.
pub struct Store {
    folder: PathBuf,
    pub plugins: Vec<Installed>,
}

impl Store {
    /// Reads and checks everything that is installed. A folder that does not exist is empty.
    pub fn open(at: &Path) -> Result<Self, StoreError> {
        let list = match read(&at.join(LIST), LONGEST_LIST) {
            Ok(list) => list,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(folder(&e)),
        };
        let entries: Vec<Entry> = match list.is_empty() {
            true => Vec::new(),
            false => serde_json::from_slice(&list).map_err(|_| StoreError::List)?,
        };
        // The name of a file is made from it.
        let is_hash = |h: &str| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit());
        if !entries.iter().all(|e| is_hash(&e.hash)) {
            return Err(StoreError::List);
        }
        let load = |entry: Entry| {
            let bytes = read(&file(at, &entry.hash), LARGEST);
            let package = match bytes {
                Err(e) => Err(format!("Its file cannot be read: {}.", e.kind())),
                Ok(bytes) if hash(&bytes) != entry.hash => {
                    Err("Its file has changed since it was installed.".into())
                }
                Ok(bytes) => Package::read(&bytes).map_err(|e| format!("Not usable: {e}.")),
            };
            Installed { entry, package }
        };
        Ok(Self {
            folder: at.to_owned(),
            plugins: entries.into_iter().map(load).collect(),
        })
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
        let is_old =
            |p: &Installed| Some(&p.entry.hash) == old.as_ref() || p.entry.hash == entry.hash;
        let mut entries: Vec<Entry> = Vec::new();
        let kept = self.plugins.iter().filter(|p| !is_old(p));
        entries.extend(kept.map(|p| p.entry.clone()));
        entries.push(entry.clone());
        self.save(&entries)?;
        self.plugins.retain(|p| !is_old(p));
        if let Some(old) = old.filter(|o| *o != entry.hash) {
            // Nothing refers to it any more, so it does no harm when this fails.
            let _ = fs::remove_file(file(&self.folder, &old));
        }
        self.plugins.push(Installed {
            entry,
            package: Ok(package),
        });
        Ok(())
    }

    pub fn remove(&mut self, hash: &str) -> Result<(), StoreError> {
        let kept = self.plugins.iter().filter(|p| p.entry.hash != hash);
        let entries: Vec<Entry> = kept.map(|p| p.entry.clone()).collect();
        self.save(&entries)?;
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
        let mut entries: Vec<Entry> = self.plugins.iter().map(|p| p.entry.clone()).collect();
        let Some(n) = entries.iter().position(|e| e.hash == hash) else {
            return Ok(());
        };
        change(&mut entries[n]);
        entries[n].hash = hash.to_owned();
        if entries[n] == self.plugins[n].entry {
            return Ok(());
        }
        self.save(&entries)?;
        self.plugins[n].entry = entries.swap_remove(n);
        Ok(())
    }

    fn save(&self, entries: &[Entry]) -> Result<(), StoreError> {
        let text = serde_json::to_vec_pretty(entries).map_err(|_| StoreError::List)?;
        write(&self.folder.join(LIST), &text).map_err(|e| folder(&e))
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
