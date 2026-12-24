//! The text of a PDF, to compare it with the study. Good enough to find a name again in what
//! word processors make, and not more: no layout, and no text from pictures.
//!
//! The file may come from anywhere, so nothing in it is trusted: work and memory have limits,
//! and what is damaged or not known is left out.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::ops::Range;

/// Of one stream when it is unpacked, and of all.
const MAX_STREAM: u64 = 32 << 20;
const MAX_UNPACKED: u64 = 128 << 20;
const MAX_DEPTH: usize = 32;
/// Values, operators and characters of all fonts.
const MAX_WORK: usize = 20_000_000;
const MAX_TEXT: usize = 8 << 20;

#[derive(Clone, Debug, PartialEq)]
enum Value {
    /// Null, true, false and what is damaged.
    Nothing,
    Number(f64),
    Name(Vec<u8>),
    Text(Vec<u8>),
    Array(Vec<Value>),
    Dict(Dict),
    Reference(u32),
    /// A word such as `Tj` or `obj`.
    Word(Vec<u8>),
}

type Dict = BTreeMap<Vec<u8>, Value>;

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

fn is_space(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

fn is_end(b: u8) -> bool {
    is_space(b) || b"()<>[]{}/%".contains(&b)
}

fn hex(b: u8) -> Option<u8> {
    char::from(b).to_digit(16).map(|d| d as u8)
}

impl Reader<'_> {
    fn peek(&self, further: usize) -> Option<u8> {
        self.data.get(self.at + further).copied()
    }

    fn skip_space(&mut self) {
        while let Some(b) = self.peek(0) {
            if b == b'%' {
                while self.peek(0).is_some_and(|b| b != b'\n' && b != b'\r') {
                    self.at += 1;
                }
            } else if is_space(b) {
                self.at += 1;
            } else {
                return;
            }
        }
    }

    fn word(&mut self) -> &[u8] {
        let from = self.at;
        while self.peek(0).is_some_and(|b| !is_end(b)) {
            self.at += 1;
        }
        &self.data[from..self.at]
    }

    /// `None` at the end, and when there is too much or it is nested too deeply.
    fn value(&mut self, depth: usize, work: &mut usize) -> Option<Value> {
        self.skip_space();
        *work = work.checked_sub(1)?;
        let first = self.peek(0)?;
        if depth > MAX_DEPTH {
            return None;
        }
        Some(match first {
            b'/' => {
                self.at += 1;
                Value::Name(unescape(self.word()))
            }
            b'(' => Value::Text(self.text()),
            b'<' if self.peek(1) == Some(b'<') => {
                self.at += 2;
                let mut dict = Dict::new();
                loop {
                    self.skip_space();
                    match self.peek(0)? {
                        b'>' => break,
                        b'/' => {}
                        // Damaged: goes on with the next name.
                        _ => {
                            self.value(depth + 1, work)?;
                            continue;
                        }
                    }
                    let Value::Name(name) = self.value(depth + 1, work)? else {
                        return None;
                    };
                    self.skip_space();
                    if self.peek(0)? == b'>' {
                        break;
                    }
                    let value = self.value_or_reference(depth + 1, work)?;
                    dict.insert(name, value);
                }
                self.at += 1 + usize::from(self.peek(1) == Some(b'>'));
                Value::Dict(dict)
            }
            b'<' => {
                self.at += 1;
                let mut digits = Vec::new();
                while let Some(b) = self.peek(0) {
                    self.at += 1;
                    if b == b'>' {
                        break;
                    }
                    digits.extend(hex(b));
                }
                let bytes = digits.chunks(2);
                let bytes = bytes.map(|d| d[0] << 4 | d.get(1).copied().unwrap_or(0));
                Value::Text(bytes.collect())
            }
            b'[' => {
                self.at += 1;
                let mut values = Vec::new();
                loop {
                    self.skip_space();
                    if self.peek(0)? == b']' {
                        self.at += 1;
                        break;
                    }
                    values.push(self.value_or_reference(depth + 1, work)?);
                }
                Value::Array(values)
            }
            b')' | b'>' | b']' | b'{' | b'}' => {
                self.at += 1;
                Value::Nothing
            }
            _ => {
                let word = self.word();
                let number = std::str::from_utf8(word).ok().filter(|_| {
                    let digits = |b: &u8| b.is_ascii_digit() || b"+-.".contains(b);
                    word.iter().all(digits)
                });
                match number.and_then(|n| n.parse().ok()) {
                    Some(number) => Value::Number(number),
                    None => Value::Word(word.to_vec()),
                }
            }
        })
    }

    /// Also knows `12 0 R`, which cannot be in the content of a page.
    fn value_or_reference(&mut self, depth: usize, work: &mut usize) -> Option<Value> {
        let value = self.value(depth, work)?;
        let Value::Number(number) = value else {
            return Some(value);
        };
        let back = self.at;
        if let Some(Value::Number(_)) = self.value(depth, work)
            && self.value(depth, work) == Some(Value::Word(b"R".to_vec()))
        {
            return Some(Value::Reference(number as u32));
        }
        self.at = back;
        Some(value)
    }

    fn text(&mut self) -> Vec<u8> {
        self.at += 1;
        let (mut out, mut open) = (Vec::new(), 1);
        while let Some(b) = self.peek(0) {
            self.at += 1;
            match b {
                b'(' => open += 1,
                b')' => {
                    open -= 1;
                    if open == 0 {
                        break;
                    }
                }
                b'\\' => {
                    let Some(next) = self.peek(0) else {
                        break;
                    };
                    self.at += 1;
                    match next {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' | b'f' => out.push(b' '),
                        b'0'..=b'7' => {
                            let mut code = u32::from(next - b'0');
                            for _ in 0..2 {
                                let Some(digit @ b'0'..=b'7') = self.peek(0) else {
                                    break;
                                };
                                code = code * 8 + u32::from(digit - b'0');
                                self.at += 1;
                            }
                            out.push(code as u8);
                        }
                        b'\r' => self.at += usize::from(self.peek(0) == Some(b'\n')),
                        b'\n' => {}
                        other => out.push(other),
                    }
                    continue;
                }
                _ => {}
            }
            out.push(b);
        }
        out
    }
}

/// `#20` in a name.
fn unescape(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len());
    let mut at = 0;
    while let Some(&b) = name.get(at) {
        let digit = |n: usize| name.get(at + n).copied().and_then(hex);
        if b == b'#'
            && let (Some(a), Some(b)) = (digit(1), digit(2))
        {
            out.push(a << 4 | b);
            at += 3;
        } else {
            out.push(b);
            at += 1;
        }
    }
    out
}

fn find(data: &[u8], what: &[u8], from: usize) -> Option<usize> {
    let data = data.get(from..)?;
    Some(from + data.windows(what.len()).position(|w| w == what)?)
}

struct Object {
    value: Value,
    /// The packed bytes, in the file.
    stream: Option<Range<usize>>,
}

struct Pdf<'a> {
    data: &'a [u8],
    objects: HashMap<u32, Object>,
    work: usize,
    unpacked: u64,
}

impl<'a> Pdf<'a> {
    /// Finds the objects without their table, which may be damaged.
    fn new(data: &'a [u8]) -> Self {
        let mut pdf = Self {
            data,
            objects: HashMap::new(),
            work: MAX_WORK,
            unpacked: MAX_UNPACKED,
        };
        let mut at = 0;
        let mut packed = Vec::new();
        while let Some(found) = find(data, b" obj", at) {
            at = found + 4;
            // Generation and number, from right to left.
            let digits = |end: usize| {
                let from = data[..end].iter().rposition(|b| !b.is_ascii_digit());
                let from = from.map_or(0, |f| f + 1);
                let number = std::str::from_utf8(&data[from..end]).ok()?;
                Some((from, number.parse::<u32>().ok()?))
            };
            let Some((generation, _)) = digits(found) else {
                continue;
            };
            let spaces = data[..generation].iter().rposition(|b| !is_space(*b));
            let Some((_, number)) = spaces.and_then(|s| digits(s + 1)) else {
                continue;
            };
            let mut reader = Reader { data, at };
            let Some(value) = reader.value_or_reference(0, &mut pdf.work) else {
                continue;
            };
            at = reader.at.max(at);
            reader.skip_space();
            let mut stream = None;
            if let Value::Dict(dict) = &value
                && data[reader.at..].starts_with(b"stream")
            {
                let mut from = reader.at + 6;
                from += usize::from(data.get(from) == Some(&b'\r'));
                from += usize::from(data.get(from) == Some(&b'\n'));
                let ends = |end: &usize| {
                    let mut after = Reader { data, at: *end };
                    after.skip_space();
                    data[after.at..].starts_with(b"endstream")
                };
                let length = match dict.get(&b"Length"[..]) {
                    Some(Value::Number(n)) => from.checked_add(*n as usize),
                    _ => None,
                };
                let end = length.filter(|e| *e <= data.len()).filter(ends);
                // Without an end there is no other object either.
                let Some(end) = end.or_else(|| find(data, b"endstream", from)) else {
                    break;
                };
                stream = Some(from..end);
                at = end;
                if is(dict, b"Type", b"ObjStm") {
                    packed.push(number);
                }
            }
            // What was changed later is further down.
            pdf.objects.insert(number, Object { value, stream });
        }
        for number in packed {
            pdf.unpack_objects(number);
        }
        pdf
    }

    fn unpack_objects(&mut self, number: u32) -> Option<()> {
        let bytes = self.stream(number)?;
        let dict = dict(&self.objects.get(&number)?.value)?;
        let get = |name: &[u8]| match dict.get(name) {
            Some(Value::Number(n)) => Some(*n as usize),
            _ => None,
        };
        let (count, first) = (get(b"N")?, get(b"First")?);
        let mut head = Reader {
            data: &bytes,
            at: 0,
        };
        for _ in 0..count {
            let Value::Number(number) = head.value(0, &mut self.work)? else {
                return None;
            };
            let Value::Number(place) = head.value(0, &mut self.work)? else {
                return None;
            };
            let mut reader = Reader {
                data: &bytes,
                at: first.checked_add(place as usize)?,
            };
            if let Some(value) = reader.value_or_reference(0, &mut self.work) {
                let object = Object {
                    value,
                    stream: None,
                };
                self.objects.entry(number as u32).or_insert(object);
            }
        }
        Some(())
    }

    fn stream(&mut self, number: u32) -> Option<Vec<u8>> {
        let object = self.objects.get(&number)?;
        let packed = &self.data[object.stream.clone()?];
        let filter = match dict(&object.value)?.get(&b"Filter"[..]) {
            None => None,
            Some(Value::Name(name)) => Some(name),
            Some(Value::Array(names)) => match &names[..] {
                [] => None,
                [Value::Name(name)] => Some(name),
                _ => return None,
            },
            _ => return None,
        };
        let limit = MAX_STREAM.min(self.unpacked);
        let mut out = Vec::new();
        match filter.map(Vec::as_slice) {
            None => out.extend(&packed[..packed.len().min(limit as usize)]),
            Some(b"FlateDecode" | b"Fl") => {
                // What comes before damage is used.
                let read = flate2::read::ZlibDecoder::new(packed);
                let _ = read.take(limit).read_to_end(&mut out);
            }
            _ => return None,
        }
        self.unpacked -= out.len() as u64;
        Some(out)
    }

    /// Follows references.
    fn get<'v>(&'v self, mut value: &'v Value) -> &'v Value {
        for _ in 0..MAX_DEPTH {
            let Value::Reference(number) = value else {
                return value;
            };
            match self.objects.get(number) {
                Some(object) => value = &object.value,
                None => break,
            }
        }
        &Value::Nothing
    }

    fn part(&self, of: &Dict, name: &[u8]) -> Option<Dict> {
        dict(self.get(of.get(name)?)).cloned()
    }

    /// The pages in their order, with the resources that they may have from above.
    fn pages(&self) -> Vec<(Dict, Dict)> {
        let catalogs = self.objects.iter().filter(|(_, o)| {
            dict(&o.value)
                .is_some_and(|d| is(d, b"Type", b"Catalog") && d.contains_key(&b"Pages"[..]))
        });
        let catalog = catalogs.max_by_key(|(number, _)| **number);
        let Some(top) = catalog.and_then(|(_, o)| dict(&o.value)?.get(&b"Pages"[..])) else {
            return Vec::new();
        };
        let (mut out, mut seen) = (Vec::new(), HashSet::new());
        let mut left = vec![(top.clone(), Dict::new())];
        while let Some((node, resources)) = left.pop() {
            // Trees without an end are cut.
            if let Value::Reference(number) = node
                && !seen.insert(number)
            {
                continue;
            }
            let Some(node) = dict(self.get(&node)) else {
                continue;
            };
            let resources = self.part(node, b"Resources").unwrap_or(resources);
            match node.get(&b"Kids"[..]).map(|k| self.get(k)) {
                Some(Value::Array(kids)) => {
                    let kids = kids.iter().rev();
                    // Only references, or a tree could be written into itself.
                    let kids = kids.filter(|k| matches!(k, Value::Reference(_)));
                    left.extend(kids.map(|k| (k.clone(), resources.clone())));
                }
                _ => out.push((node.clone(), resources)),
            }
        }
        out
    }
}

fn dict(value: &Value) -> Option<&Dict> {
    match value {
        Value::Dict(dict) => Some(dict),
        _ => None,
    }
}

fn is(dict: &Dict, key: &[u8], value: &[u8]) -> bool {
    matches!(dict.get(key), Some(Value::Name(n)) if n == value)
}

/// What the codes of a font mean.
#[derive(Default)]
struct Font {
    wide: bool,
    map: HashMap<u32, String>,
}

impl Font {
    fn read(pdf: &mut Pdf, dict: &Dict) -> Self {
        let mut font = Self {
            wide: is(dict, b"Subtype", b"Type0"),
            map: HashMap::new(),
        };
        if !font.wide {
            let encoding = dict.get(&b"Encoding"[..]).map(|e| pdf.get(e));
            let changed = match encoding {
                Some(Value::Dict(d)) => d.get(&b"Differences"[..]).map(|d| pdf.get(d)),
                _ => None,
            };
            if let Some(Value::Array(changed)) = changed {
                let mut code = 0u32;
                for value in changed {
                    match value {
                        Value::Number(n) => code = *n as u32,
                        Value::Name(name) => {
                            let meaning = glyph(name).unwrap_or_else(|| "\u{FFFD}".into());
                            font.map.insert(code, meaning);
                            code = code.saturating_add(1);
                        }
                        _ => {}
                    }
                }
            }
        }
        if let Some(Value::Reference(map)) = dict.get(&b"ToUnicode"[..])
            && let Some(map) = pdf.stream(*map)
        {
            font.learn(&map, &mut pdf.work);
        }
        font
    }

    /// From a table of codes and characters.
    fn learn(&mut self, table: &[u8], work: &mut usize) -> Option<()> {
        let mut reader = Reader { data: table, at: 0 };
        let mut values: Vec<Value> = Vec::new();
        loop {
            let value = reader.value(0, work)?;
            let Value::Word(word) = &value else {
                values.push(value);
                continue;
            };
            let text = |v: &Value| match v {
                Value::Text(text) => Some(text.clone()),
                _ => None,
            };
            match &word[..] {
                b"endbfchar" => {
                    for pair in values.as_chunks::<2>().0 {
                        if let (Some(code), Some(to)) = (text(&pair[0]), text(&pair[1])) {
                            self.map.insert(number(&code), utf16(&to));
                        }
                    }
                }
                b"endbfrange" => {
                    for range in values.as_chunks::<3>().0 {
                        let (Some(from), Some(to)) = (text(&range[0]), text(&range[1])) else {
                            continue;
                        };
                        let (from, to) = (number(&from), number(&to));
                        if to < from || to - from > 0xFFFF {
                            continue;
                        }
                        *work = work.checked_sub((to - from) as usize)?;
                        match &range[2] {
                            Value::Text(first) => {
                                let mut last = first.clone();
                                for code in from..=to {
                                    self.map.insert(code, utf16(&last));
                                    // The last byte counts up.
                                    for byte in last.iter_mut().rev() {
                                        *byte = byte.wrapping_add(1);
                                        if *byte != 0 {
                                            break;
                                        }
                                    }
                                }
                            }
                            Value::Array(each) => {
                                for (code, to) in (from..=to).zip(each) {
                                    let to = text(to).map(|t| utf16(&t));
                                    self.map.insert(code, to.unwrap_or_default());
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            values.clear();
        }
    }

    fn read_text(&self, codes: &[u8], out: &mut String) {
        for code in codes.chunks(1 + usize::from(self.wide)) {
            match self.map.get(&number(code)) {
                Some(text) => out.push_str(text),
                None if self.wide => out.push('\u{FFFD}'),
                None => out.push(windows_1252(code[0])),
            }
        }
    }
}

fn number(bytes: &[u8]) -> u32 {
    let last = bytes.iter().rev().take(4).rev();
    last.fold(0, |n, b| n << 8 | u32::from(*b))
}

fn utf16(bytes: &[u8]) -> String {
    let units: Vec<_> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .take(16)
        .map(|b| u16::from_be_bytes(*b))
        .collect();
    String::from_utf16_lossy(&units)
}

fn windows_1252(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž',
        '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}',
        'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9F => HIGH[usize::from(byte - 0x80)],
        _ => byte.into(),
    }
}

/// The character for the name of a letter in a font.
fn glyph(name: &[u8]) -> Option<String> {
    let name = std::str::from_utf8(name).ok()?;
    let mut letters = name.chars();
    let first = letters.next()?;
    let rest = letters.as_str();
    if rest.is_empty() {
        return Some(first.into());
    }
    if let Some(code) = name.strip_prefix("uni").filter(|c| c.len() == 4) {
        return char::from_u32(u32::from_str_radix(code, 16).ok()?).map(String::from);
    }
    let digits = [
        "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
    ];
    if let Some(digit) = digits.iter().position(|d| *d == name) {
        return Some(digit.to_string());
    }
    let mark = match rest {
        "grave" => '\u{300}',
        "acute" => '\u{301}',
        "circumflex" => '\u{302}',
        "tilde" => '\u{303}',
        "macron" => '\u{304}',
        "breve" => '\u{306}',
        "dotaccent" => '\u{307}',
        "dieresis" => '\u{308}',
        "ring" => '\u{30A}',
        "hungarumlaut" => '\u{30B}',
        "caron" => '\u{30C}',
        "cedilla" => '\u{327}',
        "ogonek" => '\u{328}',
        _ => {
            let other = match name {
                "space" => " ",
                "hyphen" => "-",
                "period" => ".",
                "comma" => ",",
                "underscore" => "_",
                "slash" => "/",
                "colon" => ":",
                "germandbls" => "ß",
                "oslash" => "ø",
                "Oslash" => "Ø",
                "ae" => "æ",
                "AE" => "Æ",
                "oe" => "œ",
                "OE" => "Œ",
                "lslash" => "ł",
                "Lslash" => "Ł",
                "fi" => "fi",
                "fl" => "fl",
                _ => return None,
            };
            return Some(other.into());
        }
    };
    // Put together when it is compared.
    Some(format!("{first}{mark}"))
}

struct Page {
    out: String,
    /// By the number of the object, since pages share them.
    fonts: HashMap<u32, Font>,
}

impl Page {
    fn run(
        &mut self,
        pdf: &mut Pdf,
        content: &[u8],
        resources: &Dict,
        inside: &mut Vec<u32>,
    ) -> Option<()> {
        let fonts = pdf.part(resources, b"Font").unwrap_or_default();
        let forms = pdf.part(resources, b"XObject").unwrap_or_default();
        let mut reader = Reader {
            data: content,
            at: 0,
        };
        let mut values: Vec<Value> = Vec::new();
        // Of a font that is written into the page itself.
        let mut own: HashMap<Vec<u8>, Font> = HashMap::new();
        let mut font: Option<Result<u32, Vec<u8>>> = None;
        loop {
            let value = reader.value(0, &mut pdf.work)?;
            let Value::Word(word) = value else {
                values.push(value);
                if values.len() > 1000 {
                    values.clear();
                }
                continue;
            };
            if self.out.len() > MAX_TEXT {
                return None;
            }
            match (&word[..], values.last()) {
                (b"Tf", _) => {
                    font = None;
                    if let [.., Value::Name(name), _] = &values[..]
                        && let Some(value) = fonts.get(name)
                        && let Some(dict) = dict(pdf.get(value)).cloned()
                    {
                        font = Some(match value {
                            Value::Reference(number) => {
                                if !self.fonts.contains_key(number) {
                                    let new = Font::read(pdf, &dict);
                                    self.fonts.insert(*number, new);
                                }
                                Ok(*number)
                            }
                            _ => {
                                if !own.contains_key(name) {
                                    own.insert(name.clone(), Font::read(pdf, &dict));
                                }
                                Err(name.clone())
                            }
                        });
                    }
                }
                (b"Tj" | b"TJ" | b"'" | b"\"", Some(shown)) => {
                    let font = match &font {
                        Some(Ok(number)) => self.fonts.get(number),
                        Some(Err(name)) => own.get(name),
                        None => None,
                    };
                    let plain = Font::default();
                    let font = font.unwrap_or(&plain);
                    if word != b"Tj" && word != b"TJ" {
                        self.out.push('\n');
                    }
                    let parts = match shown {
                        Value::Array(parts) => &parts[..],
                        one => std::slice::from_ref(one),
                    };
                    for part in parts {
                        match part {
                            Value::Text(codes) => font.read_text(codes, &mut self.out),
                            // As wide as a space, in thousandths of the size.
                            Value::Number(n) if *n < -200.0 => self.out.push(' '),
                            _ => {}
                        }
                    }
                }
                (b"Td" | b"TD" | b"Tm" | b"T*" | b"ET", _) => self.out.push(' '),
                (b"Do", Some(Value::Name(name))) => {
                    if let Some(Value::Reference(number)) = forms.get(name)
                        && inside.len() < 8
                        && !inside.contains(number)
                        && let Some(form) = dict(pdf.get(&Value::Reference(*number))).cloned()
                        && is(&form, b"Subtype", b"Form")
                        && let Some(content) = pdf.stream(*number)
                    {
                        let own = pdf.part(&form, b"Resources");
                        let resources = own.as_ref().unwrap_or(resources);
                        inside.push(*number);
                        self.run(pdf, &content, resources, inside);
                        inside.pop();
                    }
                }
                // The bytes of a small picture are no text.
                (b"ID", _) => reader.at = find(content, b"EI", reader.at)?,
                _ => {}
            }
            values.clear();
        }
    }
}

/// `None` when no text can be read: the PDF is encrypted, damaged or has only pictures.
pub(crate) fn text(data: &[u8]) -> Option<String> {
    if find(data, b"/Encrypt", 0).is_some() {
        return None;
    }
    let mut pdf = Pdf::new(data);
    let mut page = Page {
        out: String::new(),
        fonts: HashMap::new(),
    };
    for (node, resources) in pdf.pages() {
        let contents = match node.get(&b"Contents"[..]) {
            Some(one @ Value::Reference(_)) => match pdf.get(one) {
                Value::Array(parts) => parts.clone(),
                _ => vec![one.clone()],
            },
            Some(Value::Array(parts)) => parts.clone(),
            _ => continue,
        };
        // The parts are one text, and may be cut anywhere between two words.
        let mut content = Vec::new();
        for part in contents {
            if let Value::Reference(number) = part {
                content.extend(pdf.stream(number).unwrap_or_default());
                content.push(b'\n');
            }
        }
        page.run(&mut pdf, &content, &resources, &mut Vec::new());
        page.out.push('\n');
    }
    let readable = page.out.chars().any(char::is_alphanumeric);
    readable.then_some(page.out)
}
