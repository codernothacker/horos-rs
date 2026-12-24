//! The XML of a document as a list of pieces that can be changed.

use quick_xml::NsReader;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::ResolveResult;

use crate::error::{Error, Result};

pub(crate) const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
pub(crate) const TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
pub(crate) const TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
pub(crate) const DRAW: &str = "urn:oasis:names:tc:opendocument:xmlns:drawing:1.0";
pub(crate) const STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
pub(crate) const CONFIG: &str = "urn:oasis:names:tc:opendocument:xmlns:config:1.0";
pub(crate) const XLINK: &str = "http://www.w3.org/1999/xlink";

const MAX_DEPTH: usize = 256;
const MAX_PIECES: usize = 4_000_000;

/// The name of an element: its namespace and its local name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Name(pub Option<String>, pub String);

impl Name {
    pub fn is(&self, space: &str, local: &str) -> bool {
        self.0.as_deref() == Some(space) && self.1 == local
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Piece {
    /// `source` is what stands between `<` and `>`, without a slash.
    Open {
        name: Name,
        source: String,
        /// With the namespace. The value is without references.
        attributes: Vec<(Name, String)>,
    },
    Close {
        source: String,
    },
    /// Without references.
    Text(String),
    /// Finished XML, made by us.
    Made(String),
}

/// Reads a document. An empty element becomes an open and a close. Comments and processing
/// instructions are left out.
pub(crate) fn read(bytes: &[u8]) -> Result<Vec<Piece>> {
    let damaged = Error::Damaged("its XML cannot be read");
    // OpenDocument is UTF-8 in practice, and other encodings could hide something.
    let Ok(source) = std::str::from_utf8(bytes) else {
        return Err(damaged);
    };
    let mut reader = NsReader::from_str(source.trim_start_matches('\u{feff}'));
    let mut out: Vec<Piece> = Vec::new();
    let mut open = 0usize;
    let mut roots = 0;
    loop {
        if out.len() > MAX_PIECES {
            return Err(Error::TooLarge("too much text"));
        }
        let event = reader
            .read_event()
            .map_err(|_| Error::Damaged("its XML cannot be read"))?;
        match event {
            Event::Start(tag) => {
                roots += usize::from(open == 0);
                open += 1;
                if open > MAX_DEPTH {
                    return Err(Error::TooLarge("elements in elements"));
                }
                out.push(opened(&reader, &tag)?);
            }
            Event::Empty(tag) => {
                roots += usize::from(open == 0);
                let source = utf8(tag.name().as_ref())?;
                out.push(opened(&reader, &tag)?);
                out.push(Piece::Close { source });
            }
            Event::End(tag) => {
                open = open
                    .checked_sub(1)
                    .ok_or(Error::Damaged("its XML cannot be read"))?;
                out.push(Piece::Close {
                    source: utf8(tag.name().as_ref())?,
                });
            }
            Event::Text(text) => push_text(&mut out, &utf8(&text)?, open),
            Event::CData(text) => push_text(&mut out, &utf8(&text)?, open),
            Event::GeneralRef(reference) => {
                let name = utf8(&reference)?;
                push_text(&mut out, &unescape(&format!("&{name};"))?, open);
            }
            // Nothing of it is needed, and entities could be large or lead to files.
            Event::DocType(_) => return Err(Error::DocumentType),
            Event::Comment(_) | Event::PI(_) | Event::Decl(_) => {}
            Event::Eof => break,
        }
    }
    if open > 0 || roots != 1 {
        return Err(damaged);
    }
    Ok(out)
}

/// Text that follows text becomes one piece.
fn push_text(out: &mut Vec<Piece>, text: &str, open: usize) {
    if open == 0 {
        return;
    }
    match out.last_mut() {
        Some(Piece::Text(before)) => before.push_str(text),
        _ => out.push(Piece::Text(text.to_owned())),
    }
}

fn utf8(bytes: &[u8]) -> Result<String> {
    let text = std::str::from_utf8(bytes);
    text.map(str::to_owned)
        .map_err(|_| Error::Damaged("its XML cannot be read"))
}

/// Only the references that XML itself has.
fn unescape(text: &str) -> Result<String> {
    let done = quick_xml::escape::unescape(text);
    done.map(|t| t.into_owned())
        .map_err(|_| Error::Damaged("a reference that means nothing"))
}

fn opened(reader: &NsReader<&[u8]>, tag: &BytesStart) -> Result<Piece> {
    let name = |(space, local): (ResolveResult, &[u8])| -> Result<Name> {
        let space = match space {
            ResolveResult::Bound(space) => Some(utf8(space.as_ref())?),
            ResolveResult::Unbound => None,
            ResolveResult::Unknown(_) => return Err(Error::Damaged("a name without a meaning")),
        };
        Ok(Name(space, utf8(local)?))
    };
    let mut attributes = Vec::new();
    for attribute in tag.attributes() {
        let attribute = attribute.map_err(|_| Error::Damaged("its XML cannot be read"))?;
        let key = attribute.key;
        // Declarations of namespaces.
        if key.as_ref() == b"xmlns" || key.as_ref().starts_with(b"xmlns:") {
            continue;
        }
        let (space, local) = reader.resolver().resolve_attribute(key);
        let value = unescape(&utf8(&attribute.value)?)?;
        attributes.push((name((space, local.as_ref()))?, value));
    }
    let (space, local) = reader.resolver().resolve_element(tag.name());
    Ok(Piece::Open {
        name: name((space, local.as_ref()))?,
        source: utf8(tag)?,
        attributes,
    })
}

/// The index after the element that opens at `start`.
pub(crate) fn end_of(pieces: &[Piece], start: usize) -> usize {
    let mut open = 0usize;
    for (i, piece) in pieces.iter().enumerate().skip(start) {
        match piece {
            Piece::Open { .. } => open += 1,
            Piece::Close { .. } => {
                open = open.saturating_sub(1);
                if open == 0 {
                    return i + 1;
                }
            }
            _ => {}
        }
    }
    pieces.len()
}

pub(crate) fn write(pieces: &[Piece]) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    for piece in pieces {
        match piece {
            Piece::Open { source, .. } => {
                out.push('<');
                out.push_str(source);
                out.push('>');
            }
            Piece::Close { source } => {
                out.push_str("</");
                out.push_str(source);
                out.push('>');
            }
            Piece::Text(text) => out.push_str(&escape(text)),
            Piece::Made(xml) => out.push_str(xml),
        }
    }
    out
}

/// Text for an element or an attribute in double quotes, without what XML forbids.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' => out.push(c),
            // An editor reads it as the end of a line otherwise.
            '\r' => out.push_str("&#13;"),
            c if c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
    out
}
