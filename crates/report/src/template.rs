//! Puts values into a template.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use viewer_dicom_core::DicomFile;

use crate::error::{Error, Result};
use crate::fields::{DICOM_FIELD, DateFormat, KEY_IMAGES, MEASUREMENTS, dicom_field};
use crate::package::{Package, Removed};
use crate::table::Table;
use crate::text::{Found, find};
use crate::xml::{DRAW, OFFICE, Piece, STYLE, TABLE, TEXT, XLINK, end_of, escape};

const SVG: &str = "urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0";
const FO: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";
/// The largest key image, in centimetres.
const MOST_WIDE: f64 = 12.0;
const MOST_HIGH: f64 = 10.0;
/// Pixels of a screen in a centimetre.
const PIXELS: f64 = 96.0 / 2.54;

/// What goes into the document.
#[derive(Default)]
pub struct Content<'a> {
    /// By the name of the field, see [`crate::study_fields`]. An empty one is known, but has no value.
    pub fields: BTreeMap<String, String>,
    /// For `«DICOM_FIELD:…»`.
    pub file: Option<&'a DicomFile>,
    /// For the dates among them.
    pub dates: DateFormat,
    pub measurements: Table,
    pub key_images: Vec<KeyImage>,
}

pub struct KeyImage {
    pub png: Vec<u8>,
    pub caption: String,
}

/// A new document. Names of fields come from the template, so they say nothing about the
/// patient.
pub struct Filled {
    pub odt: Vec<u8>,
    /// Fields that mean nothing here. They are still in the text.
    pub unknown: Vec<String>,
    /// Fields without a value. They are empty in the text.
    pub missing: Vec<String>,
    /// What of the template is not in the document.
    pub removed: Vec<Removed>,
}

impl std::fmt::Debug for Filled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Filled")
            .field("bytes", &self.odt.len())
            .field("unknown", &self.unknown)
            .field("missing", &self.missing)
            .field("removed", &self.removed)
            .finish()
    }
}

struct Filler<'a> {
    content: &'a Content<'a>,
    /// Finished XML of the measurements and of the key images.
    table: String,
    images: String,
    unknown: BTreeSet<String>,
    missing: BTreeSet<String>,
}

/// Fills a template, or a document that has fields.
pub fn fill(template: &[u8], content: &Content) -> Result<Filled> {
    let mut package = Package::read(template)?;
    let mut pictures = Vec::new();
    let mut images = String::new();
    for (i, image) in content.key_images.iter().enumerate() {
        let mut name = format!("Pictures/key-image-{}.png", i + 1);
        while package.pictures.contains_key(&name) {
            name.insert("Pictures/".len(), 'x');
        }
        images += &key_image(image, i + 1, &name)?;
        pictures.push((name, image.png.clone()));
    }
    let mut filler = Filler {
        content,
        table: table(&content.measurements),
        images,
        unknown: BTreeSet::new(),
        missing: BTreeSet::new(),
    };
    let mut used = filler.part(&mut package.content);
    if let Some(styles) = &mut package.styles {
        used |= filler.part(styles);
    }
    if used {
        package.pictures.extend(pictures);
    }
    Ok(Filled {
        odt: package.write()?,
        unknown: filler.unknown.into_iter().collect(),
        missing: filler.missing.into_iter().collect(),
        removed: package.removed,
    })
}

impl Filler<'_> {
    /// Returns whether the key images are in it.
    fn part(&mut self, pieces: &mut Vec<Piece>) -> bool {
        // By the index of the piece.
        let mut changes: BTreeMap<usize, Vec<(Range<usize>, String)>> = BTreeMap::new();
        let mut before: BTreeMap<usize, String> = BTreeMap::new();
        let (mut has_table, mut has_images) = (false, false);
        for found in find(pieces) {
            let value = match &*found.name {
                name @ (MEASUREMENTS | KEY_IMAGES) => {
                    let Some(at) = place(pieces, &found) else {
                        self.unknown.insert(found.name);
                        continue;
                    };
                    let block = match name {
                        MEASUREMENTS => &self.table,
                        _ => &self.images,
                    };
                    if block.is_empty() {
                        self.missing.insert(found.name.clone());
                    } else {
                        before.entry(at).or_default().push_str(block);
                        has_table |= name == MEASUREMENTS;
                        has_images |= name == KEY_IMAGES;
                    }
                    String::new()
                }
                name => {
                    let value = match name.strip_prefix(DICOM_FIELD) {
                        Some(path) => dicom_field(self.content.file, path, self.content.dates),
                        None => self.content.fields.get(name).cloned(),
                    };
                    let Some(value) = value else {
                        self.unknown.insert(found.name);
                        continue;
                    };
                    if value.trim().is_empty() {
                        self.missing.insert(found.name.clone());
                    }
                    inline(value.trim())
                }
            };
            let mut value = Some(value);
            for (piece, range) in found.parts {
                let value = value.take().unwrap_or_default();
                changes.entry(piece).or_default().push((range, value));
            }
        }
        if has_table
            && let Some(at) = pieces.iter().position(
                |p| matches!(p, Piece::Open { name, .. } if name.is(OFFICE, "automatic-styles")),
            )
        {
            before.entry(at + 1).or_default().push_str(&table_styles());
        }

        let old = std::mem::take(pieces);
        let mut skip = 0;
        for (i, piece) in old.iter().enumerate() {
            if let Some(xml) = before.remove(&i) {
                pieces.push(Piece::Made(xml));
            }
            if i < skip {
                continue;
            }
            match (piece, changes.remove(&i)) {
                (Piece::Text(text), Some(changes)) => {
                    let mut at = 0;
                    for (range, value) in changes {
                        pieces.push(Piece::Text(text[at..range.start].to_owned()));
                        pieces.push(Piece::Made(value));
                        at = range.end;
                    }
                    pieces.push(Piece::Text(text[at..].to_owned()));
                }
                // A space that is an element of its own.
                (_, Some(_)) => skip = end_of(&old, i),
                (_, None) => pieces.push(piece.clone()),
            }
        }
        has_images
    }
}

/// Where a table or images for this field can stand: after its paragraph, or after the list
/// that this is in. `None` where only text is allowed, such as in a comment.
fn place(pieces: &[Piece], found: &Found) -> Option<usize> {
    let mut around: Vec<usize> = Vec::new();
    for (i, piece) in pieces[..found.paragraph.start].iter().enumerate() {
        match piece {
            Piece::Open { .. } => around.push(i),
            Piece::Close { .. } => drop(around.pop()),
            _ => {}
        }
    }
    let mut after = found.paragraph.end;
    for at in around.into_iter().rev() {
        let Piece::Open { name, .. } = &pieces[at] else {
            continue;
        };
        if name.is(TEXT, "list") {
            after = end_of(pieces, at);
        } else if !(name.is(TEXT, "list-item") || name.is(TEXT, "list-header")) {
            let fine = [
                (OFFICE, "text"),
                (TEXT, "section"),
                (TABLE, "table-cell"),
                (DRAW, "text-box"),
                (STYLE, "header"),
                (STYLE, "header-left"),
                (STYLE, "header-first"),
                (STYLE, "footer"),
                (STYLE, "footer-left"),
                (STYLE, "footer-first"),
            ];
            return fine.iter().any(|(s, l)| name.is(s, l)).then_some(after);
        }
    }
    None
}

/// Text in a paragraph. OpenDocument has elements for more than one space and for new lines.
fn inline(text: &str) -> String {
    let mut out = String::new();
    let mut spaces = 0;
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    for c in text.chars() {
        spaces = if c == ' ' { spaces + 1 } else { 0 };
        match c {
            '\n' => out += &format!("<text:line-break xmlns:text=\"{TEXT}\"/>"),
            '\t' => out += &format!("<text:tab xmlns:text=\"{TEXT}\"/>"),
            ' ' if spaces > 1 => out += &format!("<text:s xmlns:text=\"{TEXT}\"/>"),
            c => out += &escape(c.encode_utf8(&mut [0; 4])),
        }
    }
    out
}

fn table_styles() -> String {
    format!(
        "<style:style xmlns:style=\"{STYLE}\" style:name=\"ViewerReportCell\" \
         style:family=\"table-cell\"><style:table-cell-properties xmlns:fo=\"{FO}\" \
         fo:padding=\"0.1cm\" fo:border=\"0.5pt solid #808080\"/></style:style>\
         <style:style xmlns:style=\"{STYLE}\" style:name=\"ViewerReportHead\" \
         style:family=\"text\"><style:text-properties xmlns:fo=\"{FO}\" \
         fo:font-weight=\"bold\"/></style:style>"
    )
}

fn table(table: &Table) -> String {
    if table.rows.is_empty() || table.columns.is_empty() {
        return String::new();
    }
    let cell = |text: &str, head: bool| {
        let text = match head {
            true => format!(
                "<text:span text:style-name=\"ViewerReportHead\">{}</text:span>",
                inline(text)
            ),
            false => inline(text),
        };
        format!(
            "<table:table-cell table:style-name=\"ViewerReportCell\" \
             office:value-type=\"string\"><text:p>{text}</text:p></table:table-cell>"
        )
    };
    let row = |cells: &[String], head: bool| {
        // Every row has as many cells as there are columns.
        let cells = (0..table.columns.len()).map(|i| cells.get(i).map_or("", |c| c));
        let cells: String = cells.map(|c| cell(c, head)).collect();
        format!("<table:table-row>{cells}</table:table-row>")
    };
    let rows: String = table.rows.iter().map(|r| row(r, false)).collect();
    format!(
        "<table:table xmlns:table=\"{TABLE}\" xmlns:text=\"{TEXT}\" xmlns:office=\"{OFFICE}\" \
         table:name=\"Measurements\"><table:table-column \
         table:number-columns-repeated=\"{}\"/><table:table-header-rows>{}\
         </table:table-header-rows>{rows}</table:table>",
        table.columns.len(),
        row(&table.columns, true),
    )
}

/// Width and height.
fn png_size(png: &[u8]) -> Option<[u32; 2]> {
    let head = png.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    let sizes = head.get(4..)?.strip_prefix(b"IHDR")?;
    let number = |at| Some(u32::from_be_bytes(sizes.get(at..at + 4)?.try_into().ok()?));
    let size = [number(0)?, number(4)?];
    let fine = png.ends_with(b"IEND\xaeB`\x82") && size.iter().all(|n| (1..1 << 20).contains(n));
    fine.then_some(size)
}

fn key_image(image: &KeyImage, number: usize, name: &str) -> Result<String> {
    let [width, height] = png_size(&image.png)
        .ok_or(Error::NotPng(number))?
        .map(|n| f64::from(n) / PIXELS);
    let scale = (MOST_WIDE / width).min(MOST_HIGH / height).min(1.0);
    let (width, height) = ((width * scale).max(0.1), (height * scale).max(0.1));
    let caption = match image.caption.trim() {
        "" => String::new(),
        text => format!("<text:p>{}</text:p>", inline(text)),
    };
    // Each stands by itself, wherever the field is.
    let caption = caption.replacen("<text:p>", &format!("<text:p xmlns:text=\"{TEXT}\">"), 1);
    Ok(format!(
        "<text:p xmlns:text=\"{TEXT}\"><draw:frame xmlns:draw=\"{DRAW}\" xmlns:svg=\"{SVG}\" \
         draw:name=\"Key image {number}\" text:anchor-type=\"as-char\" \
         svg:width=\"{width:.2}cm\" svg:height=\"{height:.2}cm\" draw:z-index=\"0\">\
         <draw:image xmlns:xlink=\"{XLINK}\" xlink:href=\"{name}\" xlink:type=\"simple\" \
         xlink:show=\"embed\" xlink:actuate=\"onLoad\"/></draw:frame></text:p>{caption}"
    ))
}

/// A plain template of our own, with every field that a report usually needs.
pub fn default_template() -> Result<Vec<u8>> {
    let read = crate::xml::read;
    let package = Package::new(
        read(include_bytes!("default/content.xml"))?,
        read(include_bytes!("default/styles.xml"))?,
    );
    package.write()
}
