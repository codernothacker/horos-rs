//! A small DICOM archive for the tests, on a loopback port. Written from PS3.7 and PS3.8 with
//! the standard library only, so it shares no code with `viewer-net`.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const EXPLICIT: &str = "1.2.840.10008.1.2.1";
const FIND: u16 = 0x0020;
const GET: u16 = 0x0010;
const STORE: u16 = 0x0001;
const ECHO: u16 = 0x0030;
const CANCEL: u16 = 0x0FFF;

type Tag = (u16, u16);
pub type Values = BTreeMap<Tag, String>;

/// How the archive misbehaves.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Manner {
    #[default]
    Good,
    /// Refuses every association, because it does not know the caller.
    Rejects,
    /// Waits this long before each result and image.
    Slow(Duration),
    /// Breaks the connection off after so many results or images.
    CutsOff(u32),
}

struct Object {
    class: String,
    uid: String,
    study: String,
    series: String,
    /// Without the file header, in explicit little endian.
    data: Vec<u8>,
    values: Values,
}

pub struct Archive {
    pub port: u16,
    objects: Arc<Vec<Object>>,
    /// Values that the clients asked for, newest last.
    pub asked: Arc<Mutex<Vec<Values>>>,
    pub stored: Arc<AtomicU32>,
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn trimmed(b: &[u8]) -> String {
    let text = String::from_utf8_lossy(b);
    text.trim_matches(['\0', ' ']).to_owned()
}

/// Short values of a data set in little endian, without sequences.
fn read_values(b: &[u8], explicit: bool) -> Values {
    let (mut at, mut out) = (0, Values::new());
    while at + 8 <= b.len() {
        let tag = (u16_at(b, at), u16_at(b, at + 2));
        let long = matches!(&b[at + 4..at + 6], b"OB" | b"OW" | b"SQ" | b"UN" | b"UT");
        let (length, start) = match (explicit, long) {
            (true, false) => (usize::from(u16_at(b, at + 6)), at + 8),
            (true, true) => {
                let l = u32::from_le_bytes(b[at + 8..at + 12].try_into().unwrap());
                (l as usize, at + 12)
            }
            (false, _) => {
                let l = u32::from_le_bytes(b[at + 4..at + 8].try_into().unwrap());
                (l as usize, at + 8)
            }
        };
        if tag == (0x7FE0, 0x0010) || start + length > b.len() {
            break;
        }
        out.insert(tag, trimmed(&b[start..start + length]));
        at = start + length;
    }
    out
}

fn put_implicit(out: &mut Vec<u8>, tag: Tag, value: &[u8]) {
    out.extend(tag.0.to_le_bytes());
    out.extend(tag.1.to_le_bytes());
    out.extend((value.len() as u32).to_le_bytes());
    out.extend(value);
}

fn text_value(vr: &str, text: &str) -> Vec<u8> {
    let mut value = text.as_bytes().to_vec();
    if value.len() % 2 == 1 {
        value.push(if vr == "UI" { 0 } else { b' ' });
    }
    value
}

fn put_explicit(out: &mut Vec<u8>, tag: Tag, vr: &str, text: &str) {
    let value = text_value(vr, text);
    out.extend(tag.0.to_le_bytes());
    out.extend(tag.1.to_le_bytes());
    out.extend(vr.as_bytes());
    out.extend((value.len() as u16).to_le_bytes());
    out.extend(value);
}

impl Archive {
    /// Has these files, written by `make_test_data`.
    pub fn start(files: &[Vec<u8>], manner: Manner) -> Self {
        let objects = files.iter().map(|file| {
            let mut at = 132;
            // The file header is in explicit little endian, with short values.
            while u16_at(file, at) == 2 {
                let long = &file[at + 4..at + 6] == b"OB";
                at += match long {
                    true => {
                        12 + u32::from_le_bytes(file[at + 8..at + 12].try_into().unwrap()) as usize
                    }
                    false => 8 + usize::from(u16_at(file, at + 6)),
                };
            }
            let data = file[at..].to_vec();
            let values = read_values(&data, true);
            let of = |tag| values.get(&tag).cloned().unwrap_or_default();
            Object {
                class: of((8, 0x16)),
                uid: of((8, 0x18)),
                study: of((0x20, 0x0D)),
                series: of((0x20, 0x0E)),
                values,
                data,
            }
        });
        let objects = Arc::new(objects.collect::<Vec<_>>());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let archive = Self {
            port: listener.local_addr().unwrap().port(),
            objects,
            asked: Arc::default(),
            stored: Arc::default(),
        };
        let (objects, asked) = (Arc::clone(&archive.objects), Arc::clone(&archive.asked));
        let stored = Arc::clone(&archive.stored);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut client = Client {
                    stream,
                    contexts: BTreeMap::new(),
                    manner,
                    objects: Arc::clone(&objects),
                    asked: Arc::clone(&asked),
                    stored: Arc::clone(&stored),
                };
                std::thread::spawn(move || drop(client.serve()));
            }
        });
        archive
    }
}

struct Client {
    stream: TcpStream,
    /// Abstract syntaxes by the number of their presentation context.
    contexts: BTreeMap<u8, String>,
    manner: Manner,
    objects: Arc<Vec<Object>>,
    asked: Arc<Mutex<Vec<Values>>>,
    stored: Arc<AtomicU32>,
}

fn item(out: &mut Vec<u8>, kind: u8, data: &[u8]) {
    out.extend([kind, 0]);
    out.extend((data.len() as u16).to_be_bytes());
    out.extend(data);
}

/// Type and data of each item.
fn items(mut b: &[u8]) -> Vec<(u8, &[u8])> {
    let mut out = Vec::new();
    while b.len() >= 4 {
        let length = usize::from(u16::from_be_bytes([b[2], b[3]]));
        out.push((b[0], &b[4..4 + length]));
        b = &b[4 + length..];
    }
    out
}

impl Client {
    fn pdu(&mut self) -> std::io::Result<(u8, Vec<u8>)> {
        let mut head = [0; 6];
        self.stream.read_exact(&mut head)?;
        let length = u32::from_be_bytes([head[2], head[3], head[4], head[5]]);
        let mut body = vec![0; length as usize];
        self.stream.read_exact(&mut body)?;
        Ok((head[0], body))
    }

    fn send_pdu(&mut self, kind: u8, body: &[u8]) -> std::io::Result<()> {
        let mut out = vec![kind, 0];
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(body);
        self.stream.write_all(&out)
    }

    fn serve(&mut self) -> std::io::Result<()> {
        let (_, request) = self.pdu()?;
        if self.manner == Manner::Rejects {
            // Permanent, by the user, calling AE title not recognised.
            self.send_pdu(3, &[0, 1, 1, 3])?;
            return self.stream.shutdown(Shutdown::Write);
        }
        let mut answer = request[..68].to_vec();
        item(&mut answer, 0x10, b"1.2.840.10008.3.1.1.1");
        let mut user = Vec::new();
        item(&mut user, 0x51, &16384u32.to_be_bytes());
        item(&mut user, 0x52, b"2.25.301794261948172.1");
        for (kind, data) in items(&request[68..]) {
            if kind == 0x20 {
                let parts = items(&data[4..]);
                let known = parts
                    .iter()
                    .any(|p| p.0 == 0x40 && trimmed(p.1) == EXPLICIT);
                let mut context = vec![data[0], 0, if known { 0 } else { 4 }, 0];
                item(&mut context, 0x40, EXPLICIT.as_bytes());
                item(&mut answer, 0x21, &context);
                if known {
                    self.contexts.insert(data[0], trimmed(parts[0].1));
                }
            } else if kind == 0x50 {
                // The client may receive images: accepted as asked.
                for (kind, data) in items(data).iter().filter(|i| i.0 == 0x54) {
                    item(&mut user, *kind, data);
                }
            }
        }
        item(&mut answer, 0x50, &user);
        self.send_pdu(2, &answer)?;
        while let Some((context, command)) = self.message(false)? {
            let number = |element: u16| {
                let text = command.get(&(0, element));
                text.and_then(|t| t.parse::<u16>().ok()).unwrap_or(0)
            };
            let (field, id) = (number(0x0100), number(0x0110));
            match field {
                ECHO => self.respond(context, ECHO, id, 0, None, false)?,
                FIND => {
                    let (_, wanted) = self.message(true)?.unwrap_or_default();
                    self.asked.lock().unwrap().push(wanted.clone());
                    self.find(context, id, &wanted)?;
                }
                GET => {
                    let (_, wanted) = self.message(true)?.unwrap_or_default();
                    self.get(context, id, &wanted)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The next command or data set, or None at the end. Numbers of commands become text.
    fn message(&mut self, data: bool) -> std::io::Result<Option<(u8, Values)>> {
        let mut bytes = Vec::new();
        loop {
            let (kind, body) = self.pdu()?;
            if kind == 5 {
                self.send_pdu(6, &[0; 4])?;
                return Ok(None);
            }
            if kind != 4 {
                return Ok(None);
            }
            let mut rest = &body[..];
            while rest.len() >= 6 {
                let length = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
                let context = rest[4];
                let flags = rest[5];
                bytes.extend(&rest[6..4 + length]);
                rest = &rest[4 + length..];
                if flags & 2 != 0 {
                    let mut values = read_values(&bytes, data);
                    if !data {
                        values = numbers(&bytes, values);
                    }
                    return Ok(Some((context, values)));
                }
            }
        }
    }

    fn send_part(&mut self, context: u8, command: bool, data: &[u8]) -> std::io::Result<()> {
        let mut chunks = data.chunks(16_000).peekable();
        while let Some(chunk) = chunks.next() {
            let last = if chunks.peek().is_none() { 2 } else { 0 };
            let mut body = Vec::new();
            body.extend((chunk.len() as u32 + 2).to_be_bytes());
            body.extend([context, last | u8::from(command)]);
            body.extend(chunk);
            self.send_pdu(4, &body)?;
        }
        Ok(())
    }

    fn command(&mut self, context: u8, fields: &[(u16, Vec<u8>)]) -> std::io::Result<()> {
        let mut rest = Vec::new();
        for (element, value) in fields {
            put_implicit(&mut rest, (0, *element), value);
        }
        let mut all = Vec::new();
        put_implicit(&mut all, (0, 0), &(rest.len() as u32).to_le_bytes());
        all.extend(rest);
        self.send_part(context, true, &all)
    }

    /// `counts` are remaining, completed, failed and with a warning.
    fn respond(
        &mut self,
        context: u8,
        request: u16,
        id: u16,
        status: u16,
        counts: Option<[u16; 4]>,
        data: bool,
    ) -> std::io::Result<()> {
        let n = |v: u16| v.to_le_bytes().to_vec();
        let mut fields = vec![
            (0x0002, text_value("UI", &self.contexts[&context])),
            (0x0100, n(request | 0x8000)),
            (0x0120, n(id)),
            (0x0800, n(if data { 1 } else { 0x0101 })),
            (0x0900, n(status)),
        ];
        for (i, count) in counts.iter().flatten().enumerate() {
            fields.push((0x1020 + i as u16, n(*count)));
        }
        self.command(context, &fields)
    }

    /// Before each result and image. False when the client wants no more.
    fn go_on(&mut self, done: u32) -> std::io::Result<bool> {
        match self.manner {
            Manner::CutsOff(n) if done >= n => {
                self.stream.shutdown(Shutdown::Both)?;
                Err(std::io::ErrorKind::ConnectionAborted.into())
            }
            Manner::Slow(time) => {
                self.stream.set_read_timeout(Some(time))?;
                let waiting = self.stream.peek(&mut [0]).is_ok();
                self.stream.set_read_timeout(None)?;
                if !waiting {
                    return Ok(true);
                }
                let command = self.message(false)?;
                let field = command.and_then(|c| c.1.get(&(0, 0x0100)).cloned());
                Ok(field != Some(CANCEL.to_string()))
            }
            _ => Ok(true),
        }
    }

    fn find(&mut self, context: u8, id: u16, wanted: &Values) -> std::io::Result<()> {
        let of = |tag: Tag| wanted.get(&tag).cloned().unwrap_or_default();
        let series = of((8, 0x52)) == "SERIES";
        let (patient, study) = (of((0x10, 0x20)), of((0x20, 0x0D)));
        let objects = Arc::clone(&self.objects);
        let mut groups: BTreeMap<&str, Vec<&Object>> = BTreeMap::new();
        for o in objects.iter() {
            let has = |tag, value: &str| o.values.get(&tag).is_some_and(|v| v == value);
            let fits = (patient.is_empty() || has((0x10, 0x20), &patient))
                && (study.is_empty() || o.study == study);
            if fits {
                let key = if series { &o.series } else { &o.study };
                groups.entry(key).or_default().push(o);
            }
        }
        for (n, group) in groups.values().enumerate() {
            if !self.go_on(n as u32)? {
                return self.respond(context, FIND, id, 0xFE00, None, false);
            }
            let first = group[0];
            let mut row = Vec::new();
            let count = group.len().to_string();
            let mut distinct: Vec<&str> = group.iter().map(|o| o.series.as_str()).collect();
            distinct.dedup();
            let own = |tag: Tag| first.values.get(&tag).cloned().unwrap_or_default();
            for (tag, vr, value) in [
                ((0x0008, 0x0005), "CS", Some("ISO_IR 192".to_owned())),
                ((0x0008, 0x0020), "DA", None),
                ((0x0008, 0x0050), "SH", None),
                ((0x0008, 0x0060), "CS", None),
                ((0x0008, 0x0061), "CS", Some(own((8, 0x60)))),
                ((0x0008, 0x1030), "LO", None),
                ((0x0008, 0x103E), "LO", None),
                ((0x0010, 0x0010), "PN", None),
                ((0x0010, 0x0020), "LO", None),
                ((0x0010, 0x0030), "DA", None),
                ((0x0020, 0x000D), "UI", None),
                ((0x0020, 0x000E), "UI", None),
                ((0x0020, 0x0011), "IS", None),
                ((0x0020, 0x1206), "IS", Some(distinct.len().to_string())),
                ((0x0020, 0x1208), "IS", Some(count.clone())),
                ((0x0020, 0x1209), "IS", Some(count.clone())),
            ] {
                put_explicit(&mut row, tag, vr, &value.unwrap_or_else(|| own(tag)));
            }
            self.respond(context, FIND, id, 0xFF00, None, true)?;
            self.send_part(context, false, &row)?;
        }
        self.respond(context, FIND, id, 0, None, false)
    }

    fn get(&mut self, context: u8, id: u16, wanted: &Values) -> std::io::Result<()> {
        let of = |tag: Tag| wanted.get(&tag).cloned().unwrap_or_default();
        let (study, series) = (of((0x20, 0x0D)), of((0x20, 0x0E)));
        let objects = Arc::clone(&self.objects);
        let wanted = objects.iter();
        let wanted: Vec<_> = wanted
            .filter(|o| o.study == study && (series.is_empty() || o.series == series))
            .collect();
        let all = wanted.len() as u16;
        for (n, object) in wanted.into_iter().enumerate() {
            let n = n as u16;
            if !self.go_on(n.into())? {
                let counts = Some([all - n, n, 0, 0]);
                return self.respond(context, GET, id, 0xFE00, counts, false);
            }
            let found = self.contexts.iter().find(|c| *c.1 == object.class);
            let to = *found.expect("the class was proposed").0;
            let number = |v: u16| v.to_le_bytes().to_vec();
            self.command(
                to,
                &[
                    (0x0002, text_value("UI", &object.class)),
                    (0x0100, number(STORE)),
                    (0x0110, number(n + 1)),
                    (0x0700, number(0)),
                    (0x0800, number(1)),
                    (0x1000, text_value("UI", &object.uid)),
                ],
            )?;
            self.send_part(to, false, &object.data)?;
            let Some((_, answer)) = self.message(false)? else {
                return Ok(());
            };
            if answer.get(&(0, 0x0900)).map(String::as_str) == Some("0") {
                self.stored.fetch_add(1, Ordering::Relaxed);
            }
            let counts = Some([all - n - 1, n + 1, 0, 0]);
            self.respond(context, GET, id, 0xFF00, counts, false)?;
        }
        self.respond(context, GET, id, 0, Some([0, all, 0, 0]), false)
    }
}

/// Commands hold numbers as two bytes.
fn numbers(bytes: &[u8], mut values: Values) -> Values {
    let mut at = 0;
    while at + 8 <= bytes.len() {
        let tag = (u16_at(bytes, at), u16_at(bytes, at + 2));
        let length = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
        if length == 2 {
            values.insert(tag, u16_at(bytes, at + 8).to_string());
        }
        at += 8 + length;
    }
    values
}
