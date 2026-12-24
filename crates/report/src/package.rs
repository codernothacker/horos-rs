//! The zip file around a document. Reads with limits, and only what a text needs.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::error::{Error, Result};
use crate::xml::{self, CONFIG, DRAW, OFFICE, Piece, TABLE, TEXT, XLINK};

const MIMETYPE: &str = "application/vnd.oasis.opendocument.text";
const TEMPLATE: &str = "application/vnd.oasis.opendocument.text-template";

const MAX_FILE: usize = 64 << 20;
const MAX_ENTRIES: usize = 2000;
const MAX_ENTRY: u64 = 32 << 20;
const MAX_TOTAL: u64 = 128 << 20;

/// What was in the template and is not in the document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Removed {
    /// Macros, scripts, and what starts them.
    Macros,
    /// Objects of other programs, form controls and data sources.
    Objects,
    /// Pictures and parts that are not in the file but somewhere else.
    LinkedFiles,
    /// Links in the text that lead to a file or program. Those to websites stay.
    Links,
    /// Files in it that a text does not need.
    OtherFiles,
}

impl std::fmt::Display for Removed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Macros => "macros",
            Self::Objects => "embedded objects, form fields or data sources",
            Self::LinkedFiles => "pictures or parts that are not in the file itself",
            Self::Links => "links to files or programs",
            Self::OtherFiles => "files that a text does not need",
        })
    }
}

pub(crate) struct Package {
    pub content: Vec<Piece>,
    pub styles: Option<Vec<Piece>>,
    settings: Option<Vec<Piece>>,
    /// By name, such as `Pictures/1.png`.
    pub pictures: BTreeMap<String, Vec<u8>>,
    pub removed: Vec<Removed>,
}

fn picture_type(name: &str) -> Option<&'static str> {
    let (_, ending) = name.rsplit_once('.')?;
    Some(match &*ending.to_ascii_lowercase() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        _ => return None,
    })
}

/// Whether the bytes are of the kind that the name says.
fn is_picture(name: &str, bytes: &[u8]) -> bool {
    match picture_type(name) {
        Some("image/png") => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        Some("image/jpeg") => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        Some(_) => bytes.starts_with(b"GIF8"),
        None => false,
    }
}

impl Package {
    pub fn new(content: Vec<Piece>, styles: Vec<Piece>) -> Self {
        Self {
            content,
            styles: Some(styles),
            settings: None,
            pictures: BTreeMap::new(),
            removed: Vec::new(),
        }
    }

    pub fn read(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_FILE {
            return Err(Error::TooLarge("the file"));
        }
        let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| Error::NotOdt)?;
        if zip.len() > MAX_ENTRIES {
            return Err(Error::TooLarge("too many files in it"));
        }
        let mut entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let mut removed = Vec::new();
        let mut total = 0;
        for i in 0..zip.len() {
            let entry = zip
                .by_index_raw(i)
                .map_err(|_| Error::Damaged("a file in it"))?;
            if entry.encrypted() {
                return Err(Error::Encrypted);
            }
            let name = entry.name().map_err(|_| Error::Damaged("a file in it"))?;
            let name = name.into_owned();
            drop(entry);
            let wanted = matches!(
                &*name,
                "mimetype"
                    | "content.xml"
                    | "styles.xml"
                    | "settings.xml"
                    | "META-INF/manifest.xml"
            );
            let picture = name.strip_prefix("Pictures/");
            let picture = picture.is_some_and(|n| {
                let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_');
                n.bytes().all(plain) && !n.starts_with('.') && picture_type(n).is_some()
            });
            if !wanted && !picture {
                removed.extend(what_is_lost(&name));
                continue;
            }
            // The size in the file may be wrong, so what comes out is counted.
            let entry = zip
                .by_index(i)
                .map_err(|_| Error::Damaged("a file in it"))?;
            let mut data = Vec::new();
            let read = entry.take(MAX_ENTRY + 1).read_to_end(&mut data);
            read.map_err(|_| Error::Damaged("a file in it"))?;
            total += data.len() as u64;
            if data.len() as u64 > MAX_ENTRY || total > MAX_TOTAL {
                return Err(Error::TooLarge("a file in it"));
            }
            if picture && !is_picture(&name, &data) {
                removed.push(Removed::OtherFiles);
                continue;
            }
            if entries.insert(name, data).is_some() {
                return Err(Error::Damaged("the same file twice"));
            }
        }
        let kind = entries.remove("mimetype").ok_or(Error::NotOdt)?;
        let kind = String::from_utf8(kind).map_err(|_| Error::NotOdt)?;
        if ![MIMETYPE, TEMPLATE].contains(&kind.trim()) {
            return Err(Error::NotOdt);
        }
        // Files in it can also be encrypted by OpenDocument's own way.
        if let Some(manifest) = entries.remove("META-INF/manifest.xml") {
            let encrypted =
                |p: &Piece| matches!(p, Piece::Open { name, .. } if name.1 == "encryption-data");
            if xml::read(&manifest)?.iter().any(encrypted) {
                return Err(Error::Encrypted);
            }
        }
        let mut part = |name: &str| entries.remove(name).map(|b| xml::read(&b)).transpose();
        let content = part("content.xml")?.ok_or(Error::Damaged("it has no content"))?;
        let (styles, settings) = (part("styles.xml")?, part("settings.xml")?);
        if !matches!(content.first(), Some(Piece::Open { name, .. }) if name.is(OFFICE, "document-content"))
        {
            return Err(Error::Damaged("it has no content"));
        }
        let mut clean = |part| clean(part, &entries, &mut removed);
        let content = clean(content);
        let styles = styles.map(&mut clean);
        let settings = settings.map(&mut clean);
        removed.sort();
        removed.dedup();
        Ok(Self {
            content,
            styles,
            settings,
            pictures: entries,
            removed,
        })
    }

    pub fn write(&self) -> Result<Vec<u8>> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let packed = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let failed = |e| Error::Write(zip::result::ZipError::Io(e));
        // First and as it is, so that programs know the file by its start.
        zip.start_file("mimetype", stored)?;
        zip.write_all(MIMETYPE.as_bytes()).map_err(failed)?;
        let mut names = vec![("/", MIMETYPE), ("content.xml", "text/xml")];
        let parts = [
            ("styles.xml", &self.styles),
            ("settings.xml", &self.settings),
        ];
        zip.start_file("content.xml", packed)?;
        zip.write_all(xml::write(&self.content).as_bytes())
            .map_err(failed)?;
        for (name, part) in parts {
            if let Some(part) = part {
                zip.start_file(name, packed)?;
                zip.write_all(xml::write(part).as_bytes()).map_err(failed)?;
                names.push((name, "text/xml"));
            }
        }
        for (name, bytes) in &self.pictures {
            zip.start_file(name.as_str(), stored)?;
            zip.write_all(bytes).map_err(failed)?;
            names.push((name, picture_type(name).unwrap_or_default()));
        }
        let version = xml::escape(self.version());
        let mut manifest = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<manifest:manifest \
             xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" \
             manifest:version=\"{version}\">\n"
        );
        for (name, kind) in names {
            let of_all = match name {
                "/" => format!(" manifest:version=\"{version}\""),
                _ => String::new(),
            };
            manifest += &format!(
                " <manifest:file-entry manifest:full-path=\"{}\"{of_all} manifest:media-type=\"{kind}\"/>\n",
                xml::escape(name)
            );
        }
        manifest += "</manifest:manifest>\n";
        zip.start_file("META-INF/manifest.xml", packed)?;
        zip.write_all(manifest.as_bytes()).map_err(failed)?;
        Ok(zip.finish()?.into_inner())
    }

    fn version(&self) -> &str {
        let Some(Piece::Open { attributes, .. }) = self.content.first() else {
            return "1.2";
        };
        let version = attributes.iter().find(|(n, _)| n.is(OFFICE, "version"));
        version.map_or("1.2", |(_, v)| v)
    }
}

/// What a document of the user may be. It may have more than a template.
const MAX_UNPACKED: u64 = 1 << 30;

/// Whether this is a document from its first to its last byte. Nothing is left out or judged:
/// it is the text of the user.
pub(crate) fn whole(bytes: &[u8]) -> Result<()> {
    let damaged = |_| Error::Damaged("a file in it");
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| Error::NotOdt)?;
    if zip.len() > MAX_ENTRIES {
        return Err(Error::TooLarge("too many files in it"));
    }
    let (mut kind, mut content, mut manifest) = (Vec::new(), None, None);
    let mut left = MAX_UNPACKED;
    for i in 0..zip.len() {
        if zip.by_index_raw(i).map_err(damaged)?.encrypted() {
            return Err(Error::Encrypted);
        }
        let entry = zip.by_index(i).map_err(damaged)?;
        let name = entry.name().map_err(damaged)?.into_owned();
        // Reading to the end also compares the checksum.
        let mut entry = entry.take(left + 1);
        let read = match &*name {
            "mimetype" => entry.read_to_end(&mut kind).map(|n| n as u64),
            "content.xml" => entry
                .read_to_end(content.insert(Vec::new()))
                .map(|n| n as u64),
            "META-INF/manifest.xml" => entry
                .read_to_end(manifest.insert(Vec::new()))
                .map(|n| n as u64),
            _ => std::io::copy(&mut entry, &mut std::io::sink()),
        };
        let read = read.map_err(|_| Error::Damaged("a file in it"))?;
        left = left.checked_sub(read).ok_or(Error::TooLarge("the file"))?;
    }
    if kind.trim_ascii() != MIMETYPE.as_bytes() {
        return Err(Error::NotOdt);
    }
    if manifest.is_some_and(|m| m.windows(15).any(|w| w == b"encryption-data")) {
        return Err(Error::Encrypted);
    }
    xml::read(&content.ok_or(Error::Damaged("it has no content"))?).map(drop)
}

/// Of a file that is left out.
fn what_is_lost(name: &str) -> Option<Removed> {
    let folder = name.split('/').next().unwrap_or_default();
    match folder {
        _ if name.ends_with('/') => None,
        // Made again by the editor, or about the template and not the report.
        "Thumbnails" | "Configurations2" | "layout-cache" | "manifest.rdf" | "meta.xml" => None,
        "Basic" | "Dialogs" | "Scripts" => Some(Removed::Macros),
        _ if folder.starts_with("Object") => Some(Removed::Objects),
        _ => Some(Removed::OtherFiles),
    }
}

/// Why an element with all in it is left out.
fn unwanted(piece: &Piece, pictures: &BTreeMap<String, Vec<u8>>) -> Option<Removed> {
    let Piece::Open {
        name, attributes, ..
    } = piece
    else {
        return None;
    };
    let any = |space: &str, locals: &[&str]| locals.iter().any(|l| name.is(space, l));
    let space = name.0.as_deref().unwrap_or_default();
    if any(OFFICE, &["scripts", "event-listeners"])
        || any(TEXT, &["script", "execute-macro"])
        || space.ends_with(":script:1.0")
    {
        return Some(Removed::Macros);
    }
    let objects = [
        "object",
        "object-ole",
        "applet",
        "plugin",
        "floating-frame",
        "control",
    ];
    if any(DRAW, &objects)
        || any(OFFICE, &["forms", "dde-source"])
        || any(
            TEXT,
            &["dde-connection-decls", "dde-connection", "section-source"],
        )
        || any(TABLE, &["table-source", "dde-link"])
        || space.ends_with(":form:1.0")
        || space.ends_with(":database:1.0")
    {
        return Some(Removed::Objects);
    }
    if name.is(TEXT, "a") {
        return None;
    }
    let link = attributes.iter().find(|(n, _)| n.is(XLINK, "href"))?;
    let target = link.1.strip_prefix("./").unwrap_or(&link.1);
    let fine = target.starts_with('#') || target.is_empty() || pictures.contains_key(target);
    (!fine).then_some(Removed::LinkedFiles)
}

fn is_web_link(piece: &Piece) -> bool {
    let Piece::Open { attributes, .. } = piece else {
        return true;
    };
    attributes
        .iter()
        .filter(|(n, _)| n.is(XLINK, "href"))
        .all(|(_, to)| {
            let to = to.trim().to_ascii_lowercase();
            let starts = ["#", "http://", "https://", "mailto:"];
            starts.iter().any(|s| to.starts_with(s))
        })
}

/// Settings about the printer or a database of whoever made the template.
fn is_foreign_setting(piece: &Piece) -> bool {
    let Piece::Open {
        name, attributes, ..
    } = piece
    else {
        return false;
    };
    let unwanted = [
        "PrinterSetup",
        "PrinterName",
        "CurrentDatabase",
        "LinkUpdateMode",
    ];
    name.is(CONFIG, "config-item")
        && attributes
            .iter()
            .any(|(n, value)| n.is(CONFIG, "name") && unwanted.iter().any(|u| value.starts_with(u)))
}

fn clean(
    pieces: Vec<Piece>,
    pictures: &BTreeMap<String, Vec<u8>>,
    removed: &mut Vec<Removed>,
) -> Vec<Piece> {
    let mut out = Vec::with_capacity(pieces.len());
    let mut i = 0;
    // Links whose text stays: how many elements are open in each.
    let mut links: Vec<usize> = Vec::new();
    while i < pieces.len() {
        let piece = &pieces[i];
        let reason = unwanted(piece, pictures);
        if reason.is_some() || is_foreign_setting(piece) {
            let end = xml::end_of(&pieces, i);
            // Every document has such elements with nothing in them.
            if end > i + 2 || reason != Some(Removed::Macros) {
                removed.extend(reason);
            }
            i = end;
            continue;
        }
        i += 1;
        match piece {
            Piece::Open { name, .. } if name.is(TEXT, "a") && !is_web_link(piece) => {
                removed.push(Removed::Links);
                links.push(0);
                continue;
            }
            Piece::Open { .. } => links.iter_mut().last().into_iter().for_each(|n| *n += 1),
            Piece::Close { .. } => match links.last_mut() {
                Some(0) => {
                    links.pop();
                    continue;
                }
                Some(n) => *n -= 1,
                None => {}
            },
            _ => {}
        }
        out.push(piece.clone());
    }
    out
}
