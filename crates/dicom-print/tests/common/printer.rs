//! A DICOM printer for tests, on this computer only. It takes nothing from the crates that it
//! tests: PDUs, commands and data sets are read and written here, byte by byte, in Implicit VR
//! Little Endian (PS3.5, PS3.7, PS3.8). Films are kept as they come.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

const GREY: &str = "1.2.840.10008.5.1.1.9";
const COLOR: &str = "1.2.840.10008.5.1.1.18";
const LUT: &str = "1.2.840.10008.5.1.1.23";
const JOB: &str = "1.2.840.10008.5.1.1.14";
const SESSION: &str = "1.2.840.10008.5.1.1.1";
const FILM: &str = "1.2.840.10008.5.1.1.2";
const GREY_BOX: &str = "1.2.840.10008.5.1.1.4";
const COLOR_BOX: &str = "1.2.840.10008.5.1.1.4.1";
const PRINTER: &str = "1.2.840.10008.5.1.1.16";
const PRINTER_INSTANCE: &str = "1.2.840.10008.5.1.1.17";
const IMPLICIT: &str = "1.2.840.10008.1.2";

/// What it does and does not.
#[derive(Clone, Debug)]
pub struct Manner {
    pub grey: bool,
    pub color: bool,
    pub lut: bool,
    /// It has print jobs that can be asked about.
    pub jobs: bool,
    /// Status and what it says about it.
    pub status: (&'static str, &'static str),
    /// The answer to requests like `create film`, from this one on (counted from 1).
    pub refuses: Option<(&'static str, usize, u16)>,
    /// It ends the connection instead of answering.
    pub hangs_up: Option<(&'static str, usize)>,
    /// It never answers.
    pub sleeps: Option<(&'static str, usize)>,
    /// How each job ends. After as many questions.
    pub job_ends: (&'static str, &'static str),
    pub job_takes: usize,
    /// Event Type ID and what it says, before the answer to a request for printing.
    pub event: Option<(u16, &'static str)>,
    /// Only this AE title.
    pub knows: Option<&'static str>,
    /// It takes another film than the one that was asked for.
    pub film: Option<&'static str>,
}

impl Default for Manner {
    fn default() -> Self {
        Self {
            grey: true,
            color: true,
            lut: true,
            jobs: true,
            status: ("NORMAL", "NORMAL"),
            refuses: None,
            hangs_up: None,
            sleeps: None,
            job_ends: ("DONE", "NORMAL"),
            job_takes: 1,
            event: None,
            knows: None,
            film: None,
        }
    }
}

/// Elements of a data set. Those in sequences have the tag of the sequence before them.
pub type Data = BTreeMap<Vec<u32>, Vec<u8>>;

pub fn text(data: &Data, path: &[u32]) -> String {
    let value = data.get(path).map(Vec::as_slice).unwrap_or_default();
    let text = String::from_utf8_lossy(value);
    text.trim_matches(['\0', ' ']).to_owned()
}

pub fn number(data: &Data, path: &[u32]) -> Option<u16> {
    let value = data.get(path)?;
    Some(u16::from_le_bytes(value.as_slice().try_into().ok()?))
}

/// A film that was to be printed.
#[derive(Clone, Debug)]
pub struct Film {
    pub session: Data,
    pub film: Data,
    pub image: Data,
    /// Shape of the LUT that the film refers to.
    pub lut: String,
    pub color: bool,
}

impl Film {
    fn sequence(&self) -> u32 {
        if self.color { 0x2020_0111 } else { 0x2020_0110 }
    }

    pub fn of_image(&self, tag: u32) -> Option<u16> {
        number(&self.image, &[self.sequence(), tag])
    }

    pub fn text_of_image(&self, tag: u32) -> String {
        text(&self.image, &[self.sequence(), tag])
    }

    pub fn size(&self) -> [u32; 2] {
        let get = |tag| self.of_image(tag).unwrap_or(0).into();
        [get(0x0028_0011), get(0x0028_0010)]
    }

    /// What is on the film from the top left, as grey or as red, green and blue one after the
    /// other.
    pub fn dots(&self) -> Vec<u8> {
        let [columns, rows] = self.size().map(|n| n as usize);
        let bytes = self.image.get([self.sequence(), 0x7FE0_0010].as_slice());
        let bytes = bytes.cloned().unwrap_or_default();
        if !self.color {
            return bytes[..columns * rows].to_vec();
        }
        let count = columns * rows;
        (0..count)
            .flat_map(|i| [bytes[i], bytes[count + i], bytes[2 * count + i]])
            .collect()
    }
}

#[derive(Default)]
struct State {
    films: Vec<Film>,
    calls: Vec<String>,
    aborted: usize,
    released: usize,
}

struct Shared {
    manner: Mutex<Manner>,
    state: Mutex<State>,
    ends: AtomicBool,
    wake: Condvar,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub struct TestPrinter {
    port: u16,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl TestPrinter {
    pub fn start(manner: Manner) -> Self {
        Self::on(0, manner)
    }

    /// Port 0 takes any that is free.
    pub fn on(port: u16, manner: Manner) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let shared = Arc::new(Shared {
            manner: Mutex::new(manner),
            state: Mutex::default(),
            ends: AtomicBool::new(false),
            wake: Condvar::new(),
        });
        let of_thread = Arc::clone(&shared);
        let thread = std::thread::spawn(move || {
            for tcp in listener.incoming() {
                if of_thread.ends.load(Ordering::Relaxed) {
                    return;
                }
                let shared = Arc::clone(&of_thread);
                // Without an answer it waits here, so each has a thread of its own.
                std::thread::spawn(move || {
                    if let Ok(tcp) = tcp {
                        let _ = tcp.set_read_timeout(Some(Duration::from_secs(60)));
                        let _ = serve(tcp, &shared);
                    }
                });
            }
        });
        Self {
            port,
            shared,
            thread: Some(thread),
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn set(&self, manner: Manner) {
        *lock(&self.shared.manner) = manner;
    }

    pub fn films(&self) -> Vec<Film> {
        lock(&self.shared.state).films.clone()
    }

    /// What was asked, in this order, like `set image`.
    pub fn calls(&self) -> Vec<String> {
        lock(&self.shared.state).calls.clone()
    }

    /// Associations that were aborted and released.
    pub fn ended(&self) -> [usize; 2] {
        let state = lock(&self.shared.state);
        [state.aborted, state.released]
    }

    /// Until something is so, which another thread may still have to do.
    pub fn until(&self, what: &str, is: impl Fn(&Self) -> bool) {
        for _ in 0..1000 {
            if is(self) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("waited in vain: {what}");
    }
}

impl Drop for TestPrinter {
    fn drop(&mut self) {
        self.shared.ends.store(true, Ordering::Relaxed);
        self.shared.wake.notify_all();
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// Upper layer

fn read_pdu(tcp: &mut TcpStream) -> io::Result<(u8, Vec<u8>)> {
    let mut head = [0; 6];
    tcp.read_exact(&mut head)?;
    let len = u32::from_be_bytes([head[2], head[3], head[4], head[5]]);
    let mut body = vec![0; len as usize];
    tcp.read_exact(&mut body)?;
    Ok((head[0], body))
}

fn write_pdu(tcp: &mut TcpStream, kind: u8, body: &[u8]) -> io::Result<()> {
    let mut out = vec![kind, 0];
    out.extend((body.len() as u32).to_be_bytes());
    out.extend(body);
    tcp.write_all(&out)
}

fn part(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![kind, 0];
    out.extend((body.len() as u16).to_be_bytes());
    out.extend(body);
    out
}

fn parts(mut body: &[u8]) -> Vec<(u8, Vec<u8>)> {
    let mut out = Vec::new();
    while body.len() >= 4 {
        let len = usize::from(u16::from_be_bytes([body[2], body[3]]));
        out.push((body[0], body[4..4 + len].to_vec()));
        body = &body[4 + len..];
    }
    out
}

/// Answers the request. Gives the abstract syntaxes by the number of their context.
fn associate(
    tcp: &mut TcpStream,
    request: &[u8],
    manner: &Manner,
) -> io::Result<Option<BTreeMap<u8, String>>> {
    let calling = String::from_utf8_lossy(&request[20..36]).trim().to_owned();
    if manner.knows.is_some_and(|k| k != calling) {
        // Permanent, by the service user, calling AE title not recognized.
        write_pdu(tcp, 3, &[0, 1, 1, 3])?;
        return Ok(None);
    }
    let mut answer = request[..68].to_vec();
    answer.extend(part(0x10, b"1.2.840.10008.3.1.1.1"));
    let mut contexts = BTreeMap::new();
    for (kind, body) in parts(&request[68..]) {
        if kind != 0x20 {
            continue;
        }
        let inner = parts(&body[4..]);
        let name = |b: &[u8]| String::from_utf8_lossy(b).trim_matches('\0').to_owned();
        let of = |kind| {
            inner
                .iter()
                .filter(move |p| p.0 == kind)
                .map(|p| name(&p.1))
        };
        let class = of(0x30).next().unwrap_or_default();
        let known = match class.as_str() {
            GREY => manner.grey,
            COLOR => manner.color,
            LUT => manner.lut,
            JOB => manner.jobs,
            _ => false,
        };
        let readable = of(0x40).any(|t| t == IMPLICIT);
        let reason = match (known, readable) {
            (false, _) => 3,
            (_, false) => 4,
            _ => 0,
        };
        let mut context = vec![body[0], 0, reason, 0];
        context.extend(part(0x40, IMPLICIT.as_bytes()));
        answer.extend(part(0x21, &context));
        if reason == 0 {
            contexts.insert(body[0], class);
        }
    }
    let mut user = part(0x51, &16_384_u32.to_be_bytes());
    user.extend(part(0x52, b"1.2.826.0.1.3680043.10.999.2"));
    answer.extend(part(0x50, &user));
    write_pdu(tcp, 2, &answer)?;
    Ok(Some(contexts))
}

/// A command or data set in pieces of at most 16 KB.
fn send(tcp: &mut TcpStream, context: u8, command: bool, bytes: &[u8]) -> io::Result<()> {
    let count = bytes.len().div_ceil(16_000);
    for (i, piece) in bytes.chunks(16_000).enumerate() {
        let mut body = (piece.len() as u32 + 2).to_be_bytes().to_vec();
        body.push(context);
        body.push(u8::from(command) | if i + 1 == count { 2 } else { 0 });
        body.extend(piece);
        write_pdu(tcp, 4, &body)?;
    }
    Ok(())
}

// Data sets

fn element(tag: u32, value: &[u8]) -> Vec<u8> {
    let mut out = ((tag >> 16) as u16).to_le_bytes().to_vec();
    out.extend((tag as u16).to_le_bytes());
    let even = value.len().next_multiple_of(2);
    out.extend((even as u32).to_le_bytes());
    out.extend(value);
    // UIDs end with 0, and texts here are sent with an even length.
    out.resize(8 + even, 0);
    out
}

fn words(tag: u32, text: &str) -> Vec<u8> {
    let mut text = text.as_bytes().to_vec();
    if text.len() % 2 == 1 {
        text.push(b' ');
    }
    element(tag, &text)
}

fn reference(tag: u32, class: &str, instance: &str) -> Vec<u8> {
    let mut item = element(0x0008_1150, class.as_bytes());
    item.extend(element(0x0008_1155, instance.as_bytes()));
    element(tag, &element(0xFFFE_E000, &item))
}

fn is_sequence(tag: u32) -> bool {
    [
        0x2010_0500,
        0x2010_0510,
        0x2020_0110,
        0x2020_0111,
        0x2050_0500,
    ]
    .contains(&tag)
}

/// Reads up to the end, or to the end of the item. Gives how far.
fn parse(bytes: &[u8], path: &[u32], out: &mut Data) -> usize {
    let mut at = 0;
    while at + 8 <= bytes.len() {
        let half = |i: usize| u32::from(u16::from_le_bytes([bytes[i], bytes[i + 1]]));
        let tag = half(at) << 16 | half(at + 2);
        let len = half(at + 4) | half(at + 6) << 16;
        at += 8;
        match tag {
            // The end of an item or sequence.
            0xFFFE_E00D | 0xFFFE_E0DD => return at,
            _ if len == u32::MAX || is_sequence(tag) || tag == 0xFFFE_E000 => {
                let mut inner = path.to_vec();
                if tag != 0xFFFE_E000 {
                    inner.push(tag);
                }
                let end = match len {
                    u32::MAX => bytes.len(),
                    len => at + len as usize,
                };
                let read = parse(&bytes[at..end], &inner, out);
                at = if len == u32::MAX { at + read } else { end };
            }
            _ => {
                let end = at + len as usize;
                let mut place = path.to_vec();
                place.push(tag);
                out.insert(place, bytes[at..end].to_vec());
                at = end;
            }
        }
    }
    at
}

fn answer(command: &Data, status: u16, instance: Option<&str>, data: bool) -> Vec<u8> {
    let field = number(command, &[0x0100]).unwrap_or(0) | 0x8000;
    let class = [[0x0002_u32], [0x0003]]
        .iter()
        .find_map(|t| command.get(t.as_slice()))
        .cloned();
    let old = [[0x1000_u32], [0x1001]]
        .iter()
        .find_map(|t| command.get(t.as_slice()))
        .cloned();
    let instance = instance.map(|i| i.as_bytes().to_vec()).or(old);
    let mut body = Vec::new();
    body.extend(element(0x0002, &class.unwrap_or_default()));
    body.extend(element(0x0100, &field.to_le_bytes()));
    body.extend(element(0x0120, command.get([0x0110].as_slice()).unwrap()));
    body.extend(element(
        0x0800,
        &if data { 1_u16 } else { 0x0101 }.to_le_bytes(),
    ));
    body.extend(element(0x0900, &status.to_le_bytes()));
    if let Some(instance) = instance {
        body.extend(element(0x1000, &instance));
    }
    let mut out = element(0x0000, &(body.len() as u32).to_le_bytes());
    out.extend(body);
    out
}

fn event(class: &str, instance: &str, kind: u16) -> Vec<u8> {
    let mut body = element(0x0002, class.as_bytes());
    for (tag, value) in [(0x0100, 0x0100), (0x0110, 77_u16), (0x0800, 1)] {
        body.extend(element(tag, &value.to_le_bytes()));
    }
    body.extend(element(0x1000, instance.as_bytes()));
    body.extend(element(0x1002, &kind.to_le_bytes()));
    let mut out = element(0x0000, &(body.len() as u32).to_le_bytes());
    out.extend(body);
    out
}

/// Of one association.
#[derive(Default)]
struct Held {
    session: Data,
    luts: BTreeMap<String, String>,
    films: BTreeMap<String, (Data, String, bool)>,
    images: BTreeMap<String, Data>,
    /// How often each job was asked about.
    jobs: BTreeMap<String, usize>,
    number: usize,
    counts: BTreeMap<String, usize>,
}

fn serve(mut tcp: TcpStream, shared: &Shared) -> io::Result<()> {
    let manner = || lock(&shared.manner).clone();
    let (kind, request) = read_pdu(&mut tcp)?;
    if kind != 1 {
        return Ok(());
    }
    let Some(contexts) = associate(&mut tcp, &request, &manner())? else {
        // Until the other side has read it.
        let _ = read_pdu(&mut tcp);
        return Ok(());
    };
    let mut held = Held::default();
    let mut command: Option<(u8, Data)> = None;
    let mut bytes = Vec::new();
    loop {
        let (kind, body) = read_pdu(&mut tcp)?;
        match kind {
            4 => {}
            5 => {
                lock(&shared.state).released += 1;
                return write_pdu(&mut tcp, 6, &[0; 4]);
            }
            _ => {
                lock(&shared.state).aborted += 1;
                return Ok(());
            }
        }
        let mut rest = body.as_slice();
        while rest.len() > 6 {
            let len = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
            let (context, flags) = (rest[4], rest[5]);
            bytes.extend(&rest[6..4 + len]);
            rest = &rest[4 + len..];
            if flags & 2 == 0 {
                continue;
            }
            let mut data = Data::new();
            parse(&bytes, &[], &mut data);
            bytes.clear();
            if flags & 1 == 1 {
                if number(&data, &[0x0800]) != Some(0x0101) {
                    command = Some((context, data));
                    continue;
                }
                command = Some((context, data));
                data = Data::new();
            }
            let Some((context, command)) = command.take() else {
                return Ok(());
            };
            // The answer to an event.
            if number(&command, &[0x0100]) == Some(0x8100) {
                lock(&shared.state).calls.push("event was answered".into());
                continue;
            }
            let class = &contexts[&context];
            let go_on = call(
                &mut tcp,
                shared,
                &manner(),
                &mut held,
                context,
                class,
                &command,
                data,
            )?;
            if !go_on {
                return tcp.shutdown(Shutdown::Both);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn call(
    tcp: &mut TcpStream,
    shared: &Shared,
    manner: &Manner,
    held: &mut Held,
    context: u8,
    meta: &str,
    command: &Data,
    data: Data,
) -> io::Result<bool> {
    let field = number(command, &[0x0100]).unwrap_or(0);
    let class = match text(command, &[0x0003]) {
        none if none.is_empty() => text(command, &[0x0002]),
        class => class,
    };
    let instance = text(command, &[0x1001]);
    let what = match class.as_str() {
        SESSION => "session",
        FILM => "film",
        GREY_BOX | COLOR_BOX => "image",
        PRINTER => "printer",
        LUT => "lut",
        JOB => "job",
        other => panic!("nobody prints with {other}"),
    };
    let verb = match field {
        0x0110 => "get",
        0x0120 => "set",
        0x0130 => "print",
        0x0140 => "create",
        0x0150 => "delete",
        other => panic!("command {other:04X}"),
    };
    let name = format!("{verb} {what}");
    lock(&shared.state).calls.push(name.clone());
    let count = held.counts.entry(name.clone()).or_default();
    *count += 1;
    let count = *count;
    let is = |of: &Option<(&str, usize)>| of.is_some_and(|(n, from)| n == name && count >= from);
    if is(&manner.hangs_up) {
        return Ok(false);
    }
    if is(&manner.sleeps) {
        let mut state = lock(&shared.state);
        while !shared.ends.load(Ordering::Relaxed) {
            let wait = shared.wake.wait_timeout(state, Duration::from_millis(100));
            state = wait.unwrap_or_else(PoisonError::into_inner).0;
        }
        return Ok(false);
    }
    let status = match manner.refuses {
        Some((n, from, status)) if n == name && count >= from => status,
        _ => 0,
    };
    let fails = status != 0 && status & 0xF000 != 0xB000 && status & 0xFF00 != 0x0100
        || [0x0106, 0x0110, 0x0112, 0x0120, 0x0122, 0x0124].contains(&status);
    if fails {
        send(tcp, context, true, &answer(command, status, None, false))?;
        return Ok(true);
    }
    held.number += 1;
    let new = format!("1.2.826.0.1.3680043.10.999.3.{}", held.number);
    let mut out = Vec::new();
    let mut made = None;
    match name.as_str() {
        "get printer" => {
            assert_eq!(instance, PRINTER_INSTANCE);
            out.extend(words(0x0008_1090, "Test Printer"));
            out.extend(words(0x2110_0010, manner.status.0));
            out.extend(words(0x2110_0020, manner.status.1));
        }
        "create lut" => {
            held.luts.insert(new.clone(), text(&data, &[0x2050_0020]));
            made = Some(new);
        }
        "create session" => {
            held.session = data;
            made = Some(new);
        }
        "create film" => {
            assert_eq!(text(&data, &[0x2010_0010]), "STANDARD\\1,1");
            let color = meta == COLOR;
            let image = format!("{new}.1");
            let class = if color { COLOR_BOX } else { GREY_BOX };
            if let Some(film) = manner.film {
                out.extend(words(0x2010_0050, film));
            }
            out.extend(reference(0x2010_0510, class, &image));
            held.films.insert(new.clone(), (data, image, color));
            made = Some(new);
        }
        "set image" => {
            held.images.insert(instance, data);
        }
        "print film" => {
            assert_eq!(number(command, &[0x1008]), Some(1));
            let (film, image, color) = held.films[&instance].clone();
            let lut = text(&film, &[0x2050_0500, 0x0008_1155]);
            lock(&shared.state).films.push(Film {
                session: held.session.clone(),
                image: held.images.remove(&image).unwrap_or_default(),
                lut: held.luts.get(&lut).cloned().unwrap_or_default(),
                film,
                color,
            });
            if let Some((kind, info)) = manner.event {
                send(tcp, context, true, &event(PRINTER, PRINTER_INSTANCE, kind))?;
                send(tcp, context, false, &words(0x2110_0020, info))?;
            }
            if manner.jobs {
                out.extend(reference(0x2100_0500, JOB, &new));
                held.jobs.insert(new, 0);
            }
        }
        "get job" => {
            let asked = held.jobs.get_mut(&instance).unwrap();
            *asked += 1;
            let ends = *asked >= manner.job_takes;
            let (status, info) = if ends {
                manner.job_ends
            } else {
                ("PRINTING", "NORMAL")
            };
            out.extend(words(0x2100_0020, status));
            out.extend(words(0x2100_0030, info));
        }
        "delete film" => {
            held.films.remove(&instance);
        }
        other => panic!("nobody asks for: {other}"),
    }
    let with = !out.is_empty();
    send(
        tcp,
        context,
        true,
        &answer(command, status, made.as_deref(), with),
    )?;
    if with {
        send(tcp, context, false, &out)?;
    }
    Ok(true)
}
