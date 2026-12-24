//! Finds files by the names that a database on a Mac has for them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Lookup {
    File {
        path: PathBuf,
        size: u64,
    },
    Dir(PathBuf),
    Missing,
    /// A link leads out of the folder.
    Outside,
    Unreadable(io::ErrorKind),
}

#[derive(Clone)]
struct Entry {
    name: OsString,
    size: u64,
    is_dir: bool,
    is_link: bool,
}

struct Listing {
    path: PathBuf,
    entries: Vec<Entry>,
    exact: HashMap<String, usize>,
    /// By [`loose`] name. `None` when several files have it.
    loose: HashMap<String, Option<usize>>,
}

impl Listing {
    fn find(&self, name: &str) -> Option<&Entry> {
        let index = match self.exact.get(name) {
            Some(i) => Some(*i),
            None => self.loose.get(&loose(name)).copied().flatten(),
        };
        index.map(|i| &self.entries[i])
    }
}

/// A folder that nothing leads out of: names are looked up in listings, never joined to a
/// path, and links are followed only when they stay inside.
pub(crate) struct Folder {
    /// Without links.
    root: PathBuf,
    listings: RefCell<HashMap<PathBuf, Result<Rc<Listing>, Lookup>>>,
}

/// What a name has in common with the forms it may take on its way from a Mac to Windows:
/// composed or decomposed, other case, and characters that Windows does not allow replaced
/// by `_` or by a private one.
fn loose(name: &str) -> String {
    let same = |c: char| match c {
        '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\\' | '/' => '_',
        '\u{F000}'..='\u{F0FF}' => '_',
        c if c.is_control() => '_',
        c => c,
    };
    let name: String = name.nfc().flat_map(char::to_lowercase).map(same).collect();
    name.trim_end_matches(['.', ' ']).nfc().collect()
}

impl Folder {
    pub fn new(root: &Path) -> io::Result<Self> {
        Ok(Self {
            root: root.canonicalize()?,
            listings: RefCell::default(),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn find(&self, parts: &[&str]) -> Lookup {
        let mut at = self.root.clone();
        let mut found = Lookup::Dir(at.clone());
        for (i, part) in parts.iter().enumerate() {
            // Such a name cannot be in a listing. Refused here all the same.
            if part.is_empty() || matches!(*part, "." | "..") || part.contains(['/', '\\', '\0']) {
                return Lookup::Missing;
            }
            let listing = match self.listing(&at) {
                Ok(listing) => listing,
                Err(other) => return other,
            };
            let Some(entry) = listing.find(part) else {
                return Lookup::Missing;
            };
            found = self.entry(&listing, entry);
            match &found {
                Lookup::Dir(path) => at.clone_from(path),
                _ if i + 1 == parts.len() => {}
                Lookup::File { .. } => return Lookup::Missing,
                _ => return found,
            }
        }
        found
    }

    /// Files and folders in a folder that [`Self::find`] gave, without hidden ones.
    pub fn list(&self, dir: &Path) -> Result<Vec<(String, Lookup)>, Lookup> {
        let listing = self.listing(dir)?;
        let name = |e: &Entry| e.name.to_string_lossy().into_owned();
        let mut out: Vec<_> = listing
            .entries
            .iter()
            .map(|e| (name(e), self.entry(&listing, e)))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    /// Paths of the files in a folder and the folders in it, down to `depth`. Links are
    /// left out.
    pub fn files_below(&self, parts: &[&str], depth: u32) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let Lookup::Dir(top) = self.find(parts) else {
            return out;
        };
        let mut folders = vec![(top, depth)];
        while let Some((dir, depth)) = folders.pop() {
            let Ok(listing) = self.listing(&dir) else {
                continue;
            };
            for entry in listing.entries.iter().filter(|e| !e.is_link) {
                let path = listing.path.join(&entry.name);
                match entry.is_dir {
                    true if depth > 0 => folders.push((path, depth - 1)),
                    true => {}
                    false => out.push(path),
                }
            }
        }
        out
    }

    fn entry(&self, listing: &Listing, entry: &Entry) -> Lookup {
        let path = listing.path.join(&entry.name);
        if !entry.is_link {
            return match entry.is_dir {
                true => Lookup::Dir(path),
                false => Lookup::File {
                    path,
                    size: entry.size,
                },
            };
        }
        let real = match path.canonicalize() {
            Ok(real) => real,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Lookup::Missing,
            Err(e) => return Lookup::Unreadable(e.kind()),
        };
        if !real.starts_with(&self.root) {
            return Lookup::Outside;
        }
        match real.metadata() {
            Ok(m) if m.is_dir() => Lookup::Dir(real),
            Ok(m) => Lookup::File {
                path: real,
                size: m.len(),
            },
            Err(e) => Lookup::Unreadable(e.kind()),
        }
    }

    fn listing(&self, dir: &Path) -> Result<Rc<Listing>, Lookup> {
        if let Some(known) = self.listings.borrow().get(dir) {
            return known.clone();
        }
        let listing = self.read(dir).map(Rc::new);
        let mut listings = self.listings.borrow_mut();
        listings.insert(dir.to_owned(), listing.clone());
        listing
    }

    fn read(&self, dir: &Path) -> Result<Listing, Lookup> {
        let failed = |e: io::Error| match e.kind() {
            io::ErrorKind::NotFound => Lookup::Missing,
            kind => Lookup::Unreadable(kind),
        };
        // Also for junctions of Windows, wherever they are in the path.
        if !dir.canonicalize().map_err(failed)?.starts_with(&self.root) {
            return Err(Lookup::Outside);
        }
        let mut listing = Listing {
            path: dir.to_owned(),
            entries: Vec::new(),
            exact: HashMap::new(),
            loose: HashMap::new(),
        };
        for entry in dir.read_dir().map_err(failed)? {
            // The rest of a listing that breaks off would seem to be missing.
            let entry = entry.map_err(failed)?;
            let name = entry.file_name();
            let text = name.to_string_lossy();
            // `._name` is what a Mac stores beside a file on foreign disks.
            if text.starts_with('.') {
                continue;
            }
            let kind = entry.file_type().map_err(failed)?;
            let size = match kind.is_file() {
                true => entry.metadata().map_err(failed)?.len(),
                false => 0,
            };
            if !kind.is_file() && !kind.is_dir() && !kind.is_symlink() {
                continue;
            }
            let index = listing.entries.len();
            listing.exact.insert(text.clone().into_owned(), index);
            let same = listing.loose.entry(loose(&text));
            same.and_modify(|i| *i = None).or_insert(Some(index));
            listing.entries.push(Entry {
                name,
                size,
                is_dir: kind.is_dir(),
                is_link: kind.is_symlink(),
            });
        }
        Ok(listing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_a_mac() {
        // Composed and decomposed, case, and what Windows does not allow.
        assert_eq!(loose("Übung é.RTF"), loose("U\u{308}bung e\u{301}.rtf"));
        assert_eq!(loose("a:b?.rtf"), loose("a\u{F022}b\u{F025}.rtf"));
        assert_eq!(loose("a:b?.rtf"), loose("a_b_.rtf"));
        assert_ne!(loose("a.rtf"), loose("b.rtf"));
    }

    #[test]
    fn ambiguous_names_are_missing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a_b"), "1").unwrap();
        std::fs::write(dir.path().join("a\u{F022}b"), "2").unwrap();
        let folder = Folder::new(dir.path()).unwrap();
        assert_eq!(folder.find(&["a:b"]), Lookup::Missing);
        assert!(matches!(folder.find(&["a_b"]), Lookup::File { .. }));
        assert_eq!(folder.find(&["..", "a_b"]), Lookup::Missing);
        assert_eq!(folder.find(&["a_b", "c"]), Lookup::Missing);
    }
}
