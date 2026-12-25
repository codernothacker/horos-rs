//! A plug-in is one file: a zip with `plugin.json`, `module.wasm`, and if its author wants,
//! `LICENSE.txt` and `README.txt`. It is only read into memory, never unpacked to the disk.

use crate::{Manifest, ManifestError, Module, ModuleError};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read, Write};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// Of the file.
pub const LARGEST: u64 = 5 << 20;

/// What may be in it, and how large that is unpacked. A module is translated before the user has
/// agreed to it, and at each start, so its size is also a limit for that time.
const ENTRIES: [(&str, u64); 4] = [
    (MANIFEST, 256 << 10),
    (MODULE, 4 << 20),
    ("LICENSE.txt", 256 << 10),
    ("README.txt", 256 << 10),
];
const MANIFEST: &str = "plugin.json";
const MODULE: &str = "module.wasm";
/// The end of a zip file without a comment.
const END: usize = 22;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PackageError {
    #[error("the file is larger than {} MB", LARGEST >> 20)]
    TooLarge,
    #[error("it is not a plug-in for this program: {0}")]
    NotAPackage(&'static str),
    #[error(
        "it contains something other than plugin.json, module.wasm, LICENSE.txt and README.txt"
    )]
    OtherEntry,
    #[error("{0} is too large when it is unpacked")]
    Bomb(&'static str),
    #[error("{0} is missing in it")]
    Missing(&'static str),
    #[error("{0} in it is damaged")]
    Damaged(&'static str),
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    #[error(transparent)]
    Module(#[from] ModuleError),
}

/// Checked, and ready to run.
#[derive(Clone)]
pub struct Package {
    pub manifest: Manifest,
    pub module: Module,
    pub licence: Option<String>,
    pub readme: Option<String>,
    /// SHA-256 of the file, in hexadecimal digits.
    pub hash: String,
}

/// SHA-256, in hexadecimal digits.
pub fn hash(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

impl Package {
    pub fn read(bytes: &[u8]) -> Result<Self, PackageError> {
        let [manifest, module, licence, readme] = unpack(bytes)?;
        let manifest = Manifest::read(&manifest.ok_or(PackageError::Missing(MANIFEST))?)?;
        let module = module.ok_or(PackageError::Missing(MODULE))?;
        let text = |bytes: Vec<u8>| {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            crate::check::clean_lines(&text, 200_000)
        };
        Ok(Self {
            module: Module::new(&module, &manifest)?,
            manifest,
            licence: licence.map(text),
            readme: readme.map(text),
            hash: hash(bytes),
        })
    }
}

fn unpack(bytes: &[u8]) -> Result<[Option<Vec<u8>>; 4], PackageError> {
    if bytes.len() as u64 > LARGEST {
        return Err(PackageError::TooLarge);
    }
    let not_zip = PackageError::NotAPackage("it is no zip file");
    let end = bytes.len().checked_sub(END).ok_or(not_zip.clone())?;
    if !bytes[end..].starts_with(b"PK\x05\x06") {
        return Err(not_zip);
    }
    // Before the reader sees it, which would go through as many as the file says.
    let entries = u16::from_le_bytes([bytes[end + 10], bytes[end + 11]]);
    if usize::from(entries) > ENTRIES.len() {
        return Err(PackageError::OtherEntry);
    }
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| not_zip)?;
    // Two with the same name are one for the reader.
    if zip.len() != usize::from(entries) {
        return Err(PackageError::NotAPackage("its list of contents is wrong"));
    }
    let mut out = [const { None }; 4];
    for n in 0..zip.len() {
        let damaged = PackageError::NotAPackage("its contents cannot be read");
        let mut entry = zip.by_index(n).map_err(|_| damaged)?;
        // Compared with the few that are known, so that no path is ever made from it.
        let known = ENTRIES
            .iter()
            .position(|e| e.0.as_bytes() == entry.name_raw());
        let place = known.filter(|_| !entry.is_dir() && !entry.is_symlink());
        let place = place.ok_or(PackageError::OtherEntry)?;
        let (name, largest) = ENTRIES[place];
        // What the header says may be a lie, so what comes out is counted.
        let mut content = Vec::new();
        let read = (&mut entry).take(largest + 1).read_to_end(&mut content);
        if content.len() as u64 > largest {
            return Err(PackageError::Bomb(name));
        }
        read.map_err(|_| PackageError::Damaged(name))?;
        out[place] = Some(content);
    }
    Ok(out)
}

/// Makes a package, for those who write plug-ins. Checks what [`Package::read`] checks.
pub fn pack(
    manifest: &[u8],
    module: &[u8],
    licence: Option<&[u8]>,
    readme: Option<&[u8]>,
) -> Result<Vec<u8>, PackageError> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(zip::DateTime::default());
    let contents = [Some(manifest), Some(module), licence, readme];
    for ((name, _), content) in ENTRIES.iter().zip(contents) {
        let Some(content) = content else { continue };
        let failed = |_| PackageError::Damaged(name);
        zip.start_file(*name, options).map_err(failed)?;
        zip.write_all(content)
            .map_err(|_| PackageError::Damaged(name))?;
    }
    let done = zip.finish().map_err(|_| PackageError::Damaged(MODULE))?;
    let bytes = done.into_inner();
    Package::read(&bytes)?;
    Ok(bytes)
}
