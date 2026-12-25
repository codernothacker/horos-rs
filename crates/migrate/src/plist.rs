//! Property lists of macOS, as far as album files need them: XML is read and written, the
//! binary form is read. What a file says is not trusted: nothing is nested deeper than
//! [`DEPTH`], and no object of a binary file is used so often that a small file becomes a
//! large list.

use std::collections::BTreeMap;

const DEPTH: u32 = 16;
/// Values in one file, also when they are named several times.
const MOST: usize = 4_000_000;
/// Bytes of text in one binary file, where many values can share one.
const MOST_TEXT: usize = 256 << 20;
/// 2001-01-01 in seconds since 1970, where the binary form begins to count.
const REFERENCE: f64 = 978_307_200.0;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Value {
    Text(String),
    Bool(bool),
    Number(f64),
    /// Seconds since 1970.
    Date(i64),
    List(Vec<Value>),
    Dict(BTreeMap<String, Value>),
    /// Data, and what else there is.
    Other,
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Dict(all) => all.get(key),
            _ => None,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    /// As `boolValue` of macOS.
    pub fn is_true(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Number(n) => *n != 0.0,
            Self::Text(t) => matches!(t.as_bytes().first(), Some(b'Y' | b'y' | b'T' | b't' | b'1')),
            _ => false,
        }
    }
}

pub(crate) fn read(bytes: &[u8]) -> Option<Value> {
    if bytes.starts_with(b"bplist00") {
        return binary(bytes);
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let mut xml = Xml {
        rest: std::str::from_utf8(bytes).ok()?,
        values: 0,
    };
    let Tag::Open("plist") = xml.next()? else {
        return None;
    };
    let first = xml.next()?;
    let value = xml.value(first, 0)?;
    matches!(xml.next()?, Tag::Close("plist")).then_some(value)
}

// XML

struct Xml<'a> {
    rest: &'a str,
    values: usize,
}

enum Tag<'a> {
    Open(&'a str),
    Close(&'a str),
    Empty(&'a str),
}

impl<'a> Xml<'a> {
    /// Up to and without `end`, which is skipped.
    fn until(&mut self, end: &str) -> Option<&'a str> {
        let (before, after) = self.rest.split_once(end)?;
        self.rest = after;
        Some(before)
    }

    /// The next tag. Between tags there is only white space.
    fn next(&mut self) -> Option<Tag<'a>> {
        loop {
            if !self.until("<")?.trim().is_empty() {
                return None;
            }
            if self.rest.starts_with("!--") {
                self.until("-->")?;
            } else if self.rest.starts_with(['?', '!']) {
                // No declarations of entities: those would hide in brackets.
                if self.until(">")?.contains('[') {
                    return None;
                }
            } else {
                break;
            }
        }
        let tag = self.until(">")?;
        let name = |tag: &'a str| tag.split_whitespace().next().unwrap_or_default();
        Some(if let Some(tag) = tag.strip_prefix('/') {
            Tag::Close(name(tag))
        } else if let Some(tag) = tag.strip_suffix('/') {
            Tag::Empty(name(tag))
        } else {
            Tag::Open(name(tag))
        })
    }

    /// The text of an element up to its end.
    fn text(&mut self, name: &str) -> Option<String> {
        let mut out = String::new();
        loop {
            let piece = self.until("<")?;
            unescape(piece, &mut out)?;
            if let Some(rest) = self.rest.strip_prefix("![CDATA[") {
                self.rest = rest;
                out.push_str(self.until("]]>")?);
            } else if self.rest.starts_with("!--") {
                self.until("-->")?;
            } else {
                let end = self.until(">")?.strip_prefix('/')?;
                return (end.trim() == name).then_some(out);
            }
        }
    }

    fn value(&mut self, tag: Tag<'a>, depth: u32) -> Option<Value> {
        self.values += 1;
        if depth > DEPTH || self.values > MOST {
            return None;
        }
        let name = match tag {
            Tag::Empty("true") => return Some(Value::Bool(true)),
            Tag::Empty("false") => return Some(Value::Bool(false)),
            Tag::Empty("array") => return Some(Value::List(Vec::new())),
            Tag::Empty("dict") => return Some(Value::Dict(BTreeMap::new())),
            Tag::Empty("string") => return Some(Value::Text(String::new())),
            Tag::Empty("data") => return Some(Value::Other),
            Tag::Open(name) => name,
            Tag::Empty(_) | Tag::Close(_) => return None,
        };
        Some(match name {
            "string" => Value::Text(self.text(name)?),
            "integer" | "real" => Value::Number(self.text(name)?.trim().parse().ok()?),
            "date" => Value::Date(seconds(self.text(name)?.trim())?),
            "true" | "false" => {
                self.text(name)?;
                Value::Bool(name == "true")
            }
            "data" => {
                self.text(name)?;
                Value::Other
            }
            "array" => {
                let mut all = Vec::new();
                loop {
                    match self.next()? {
                        Tag::Close("array") => return Some(Value::List(all)),
                        tag => all.push(self.value(tag, depth + 1)?),
                    }
                }
            }
            "dict" => {
                let mut all = BTreeMap::new();
                loop {
                    let key = match self.next()? {
                        Tag::Close("dict") => return Some(Value::Dict(all)),
                        Tag::Open("key") => self.text("key")?,
                        Tag::Empty("key") => String::new(),
                        _ => return None,
                    };
                    let tag = self.next()?;
                    let value = self.value(tag, depth + 1)?;
                    all.insert(key, value);
                }
            }
            _ => return None,
        })
    }
}

fn unescape(text: &str, out: &mut String) -> Option<()> {
    let mut pieces = text.split('&');
    out.push_str(pieces.next().unwrap_or_default());
    for piece in pieces {
        let (name, rest) = piece.split_once(';')?;
        out.push(match name {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let number = name.strip_prefix('#')?;
                let code = match number.strip_prefix('x') {
                    Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                    None => number.parse().ok()?,
                };
                char::from_u32(code)?
            }
        });
        out.push_str(rest);
    }
    Some(())
}

/// Of `2025-01-31T12:30:00Z`.
fn seconds(text: &str) -> Option<i64> {
    let (date, time) = text.strip_suffix('Z')?.split_once('T')?;
    let digits: String = date.split('-').collect();
    let day = crate::predicate::day_number(&digits)?;
    let mut parts = time.split(':').map(str::parse::<i64>);
    let mut part = |most: i64| {
        let n = parts.next()?.ok()?;
        (0..=most).contains(&n).then_some(n)
    };
    let (h, m, s) = (part(23)?, part(59)?, part(60)?);
    Some(day * 86_400 + h * 3600 + m * 60 + s)
}

pub(crate) fn write(value: &Value) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n",
    );
    put(value, 0, &mut out);
    out.push_str("</plist>\n");
    out
}

fn put(value: &Value, depth: usize, out: &mut String) {
    let tabs = "\t".repeat(depth);
    out.push_str(&tabs);
    match value {
        Value::Text(text) => {
            out.push_str("<string>");
            escape(text, out);
            out.push_str("</string>\n");
        }
        Value::Bool(b) => out.push_str(if *b { "<true/>\n" } else { "<false/>\n" }),
        Value::Number(n) if n.fract() == 0.0 && n.abs() < 1e15 => {
            out.push_str(&format!("<integer>{n:.0}</integer>\n"));
        }
        Value::Number(n) => out.push_str(&format!("<real>{n}</real>\n")),
        Value::Date(at) => {
            let (day, s) = (at.div_euclid(86_400), at.rem_euclid(86_400));
            let date = crate::predicate::calendar_date(day).unwrap_or_else(|| "20010101".into());
            let (y, m, d) = (&date[..4], &date[4..6], &date[6..]);
            let (h, min, s) = (s / 3600, s / 60 % 60, s % 60);
            out.push_str(&format!(
                "<date>{y}-{m}-{d}T{h:02}:{min:02}:{s:02}Z</date>\n"
            ));
        }
        Value::List(all) if all.is_empty() => out.push_str("<array/>\n"),
        Value::List(all) => {
            out.push_str("<array>\n");
            for value in all {
                put(value, depth + 1, out);
            }
            out.push_str(&format!("{tabs}</array>\n"));
        }
        Value::Dict(all) if all.is_empty() => out.push_str("<dict/>\n"),
        Value::Dict(all) => {
            out.push_str("<dict>\n");
            for (key, value) in all {
                out.push_str(&format!("{tabs}\t<key>"));
                escape(key, out);
                out.push_str("</key>\n");
                put(value, depth + 1, out);
            }
            out.push_str(&format!("{tabs}</dict>\n"));
        }
        Value::Other => out.push_str("<data></data>\n"),
    }
}

fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            // Not allowed in XML, not even escaped.
            '\0'..='\u{8}' | '\u{B}' | '\u{C}' | '\u{E}'..='\u{1F}' | '\u{FFFE}' | '\u{FFFF}' => {}
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
}

// The binary form

struct Binary<'a> {
    bytes: &'a [u8],
    offsets: Vec<usize>,
    /// Of a reference to an object.
    reference: usize,
    values: usize,
    text: usize,
}

fn number(bytes: &[u8]) -> Option<u64> {
    if bytes.is_empty() || bytes.len() > 8 {
        return None;
    }
    Some(bytes.iter().fold(0, |n, b| n << 8 | u64::from(*b)))
}

fn binary(bytes: &[u8]) -> Option<Value> {
    let end = bytes.len().checked_sub(32)?;
    let trailer = &bytes[end..];
    let (size, reference) = (usize::from(trailer[6]), usize::from(trailer[7]));
    let at = |i: usize| usize::try_from(number(&trailer[i..i + 8])?).ok();
    let (count, top, table) = (at(8)?, at(16)?, at(24)?);
    // Each object has at least one byte, so this many cannot be more than the file.
    let table = bytes.get(table..end)?;
    if count > MOST || size == 0 || reference == 0 || count.checked_mul(size)? > table.len() {
        return None;
    }
    let offsets = table.chunks_exact(size).take(count);
    let offsets = offsets.map(|o| usize::try_from(number(o)?).ok());
    let mut reader = Binary {
        bytes: &bytes[..end],
        offsets: offsets.collect::<Option<_>>()?,
        reference,
        values: 0,
        text: 0,
    };
    reader.object(top, 0)
}

impl<'a> Binary<'a> {
    fn object(&mut self, index: usize, depth: u32) -> Option<Value> {
        self.values += 1;
        if depth > DEPTH || self.values > MOST {
            return None;
        }
        let at = *self.offsets.get(index)?;
        let marker = *self.bytes.get(at)?;
        let (kind, low) = (marker >> 4, usize::from(marker & 15));
        let mut from = at + 1;
        Some(match kind {
            0 => match low {
                8 => Value::Bool(false),
                9 => Value::Bool(true),
                _ => Value::Other,
            },
            1 => {
                let bytes = self.take(from, 1 << low.min(8))?;
                match bytes.len() {
                    // Of eight bytes they have a sign.
                    8 => Value::Number(number(bytes)? as i64 as f64),
                    1..8 => Value::Number(number(bytes)? as f64),
                    _ => Value::Other,
                }
            }
            2 | 3 => {
                let n = match low {
                    2 => f64::from(f32::from_be_bytes(self.take(from, 4)?.try_into().ok()?)),
                    3 => f64::from_be_bytes(self.take(from, 8)?.try_into().ok()?),
                    _ => return None,
                };
                match kind {
                    3 => Value::Date((n + REFERENCE).floor() as i64),
                    _ => Value::Number(n),
                }
            }
            5 | 6 => {
                let len = self.len(low, &mut from)?;
                self.text = self.text.checked_add(len)?;
                if self.text > MOST_TEXT {
                    return None;
                }
                if kind == 5 {
                    let text = std::str::from_utf8(self.take(from, len)?).ok()?;
                    Value::Text(text.to_owned())
                } else {
                    let bytes = self.take(from, len.checked_mul(2)?)?;
                    let units = bytes.as_chunks::<2>().0.iter();
                    let units: Vec<u16> = units.map(|b| u16::from_be_bytes(*b)).collect();
                    Value::Text(String::from_utf16(&units).ok()?)
                }
            }
            10 | 12 => {
                let len = self.len(low, &mut from)?;
                let all = self.references(from, len)?;
                let all = all.into_iter().map(|o| self.object(o, depth + 1));
                Value::List(all.collect::<Option<_>>()?)
            }
            13 => {
                let len = self.len(low, &mut from)?;
                let keys = self.references(from, len)?;
                let values = self.references(from + len * self.reference, len)?;
                let mut all = BTreeMap::new();
                for (key, value) in keys.into_iter().zip(values) {
                    let Value::Text(key) = self.object(key, depth + 1)? else {
                        return None;
                    };
                    all.insert(key, self.object(value, depth + 1)?);
                }
                Value::Dict(all)
            }
            _ => Value::Other,
        })
    }

    fn take(&self, from: usize, len: usize) -> Option<&'a [u8]> {
        self.bytes.get(from..from.checked_add(len)?)
    }

    /// Longer ones have their length in a number that follows.
    fn len(&self, low: usize, from: &mut usize) -> Option<usize> {
        if low != 15 {
            return Some(low);
        }
        let marker = *self.bytes.get(*from)?;
        if marker >> 4 != 1 || marker & 15 > 3 {
            return None;
        }
        let size = 1 << (marker & 15);
        let len = number(self.take(*from + 1, size)?)?;
        *from += 1 + size;
        usize::try_from(len).ok()
    }

    fn references(&self, from: usize, len: usize) -> Option<Vec<usize>> {
        let bytes = self.take(from, len.checked_mul(self.reference)?)?;
        let all = bytes.chunks_exact(self.reference);
        all.map(|r| usize::try_from(number(r)?).ok()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `plistlib` of Python 3 makes of
    /// `[{"name": "Größe & <Ort>", "smartAlbum": True, "n": -3, "d": datetime(2025, 1, 31, 12,
    /// 30), "studies": [{"studyInstanceUID": "1.2.3"}, {}]}]`, as XML and as a binary file.
    const XML: &str = include_str!("../tests/fixtures/plistlib.xml");
    const BINARY: &[u8] = include_bytes!("../tests/fixtures/plistlib.bin");

    fn expected() -> Value {
        let dict = |all: &[(&str, Value)]| {
            Value::Dict(
                all.iter()
                    .map(|(k, v)| ((*k).to_owned(), v.clone()))
                    .collect(),
            )
        };
        let study = dict(&[("studyInstanceUID", Value::Text("1.2.3".into()))]);
        Value::List(vec![dict(&[
            ("name", Value::Text("Gr\u{f6}\u{df}e & <Ort>".into())),
            ("smartAlbum", Value::Bool(true)),
            ("n", Value::Number(-3.0)),
            // date -u -r 1738326600
            ("d", Value::Date(1_738_326_600)),
            ("studies", Value::List(vec![study, dict(&[])])),
        ])])
    }

    #[test]
    fn both_forms() {
        assert_eq!(read(XML.as_bytes()), Some(expected()));
        assert_eq!(read(BINARY), Some(expected()));
        assert_eq!(read(write(&expected()).as_bytes()), Some(expected()));
        // Both write the keys in order.
        assert_eq!(write(&expected()), XML.replace('\r', ""));
    }

    #[test]
    fn damaged_files_end() {
        for n in 0..BINARY.len() {
            read(&BINARY[..n]);
            for bit in [1, 0x10, 0x80, 0xFF] {
                let mut bytes = BINARY.to_vec();
                bytes[n] ^= bit;
                read(&bytes);
            }
        }
        for n in (0..XML.len()).filter(|n| XML.is_char_boundary(*n)) {
            assert!(read(&XML.as_bytes()[..n]).is_none() || n > XML.len() - 3);
        }
        let deep = format!("<plist>{}</plist>", "<array>".repeat(1_000_000));
        assert_eq!(read(deep.as_bytes()), None);
        // An array that has itself in it.
        let mut own = b"bplist00\xA1\x00\x08".to_vec();
        own.extend([0; 6]);
        own.extend([1, 1]);
        for n in [1u64, 0, 10] {
            own.extend(n.to_be_bytes());
        }
        assert_eq!(read(&own), None);
        // A text of 60 kB that is named 60 000 times.
        let mut shared = b"bplist00\xAF\x11\xEA\x60".to_vec();
        shared.extend([1; 60_000]);
        let text = shared.len() as u64;
        shared.extend(b"\x5F\x11\xEA\x60");
        shared.extend([b'a'; 60_000]);
        let table = shared.len() as u64;
        shared.extend(8_u32.to_be_bytes());
        shared.extend((text as u32).to_be_bytes());
        shared.extend([0, 0, 0, 0, 0, 0, 4, 1]);
        for n in [2, 0, table] {
            shared.extend(n.to_be_bytes());
        }
        assert_eq!(read(&shared), None);
        // Entities of its own, with which a small text becomes a large one.
        let lol = "<!DOCTYPE plist [<!ENTITY a \"aaaa\">]><plist><string>&a;</string></plist>";
        assert_eq!(read(lol.as_bytes()), None);
    }
}
