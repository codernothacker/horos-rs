//! Calls of programs on this computer.

use crate::order::{Order, Wrong};
use crate::rpc::{Answer, NotDone, answered, read, refused};
use base64::Engine;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;

const HEAD: usize = 8 << 10;
const BODY: usize = 16 << 10;
/// For the whole request.
const TIME: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });
/// How long the viewer may take until it shows something.
const DONE: Duration = Duration::from_secs(20);
const GUESTS: usize = 4;
const LOOK: Duration = Duration::from_millis(50);

/// 32 digits that nobody can guess.
pub fn new_token() -> Option<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// An order, and where to say what came of it.
pub struct Asked {
    pub order: Order,
    pub answer: Sender<Result<Answer, NotDone>>,
}

/// Listens on 127.0.0.1 until it is dropped.
pub struct Server {
    stop: Arc<AtomicBool>,
    address: SocketAddr,
    listens: Option<JoinHandle<()>>,
}

struct Desk {
    token: String,
    port: u16,
    asked: Box<dyn Fn(Asked) -> bool + Send + Sync>,
    guests: AtomicUsize,
    stop: Arc<AtomicBool>,
}

impl Server {
    /// `asked` gets each order on a thread of the server, and is `false` when nobody takes it.
    pub fn start(
        port: u16,
        token: &str,
        asked: impl Fn(Asked) -> bool + Send + Sync + 'static,
    ) -> io::Result<Self> {
        if token.len() < 16 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let desk = Arc::new(Desk {
            token: token.to_owned(),
            port: address.port(),
            asked: Box::new(asked),
            guests: AtomicUsize::new(0),
            stop: Arc::clone(&stop),
        });
        let thread = std::thread::Builder::new().name("control".into());
        let listens = Some(thread.spawn(move || listen(&listener, &desk))?);
        Ok(Self {
            stop,
            address,
            listens,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // It looks often enough. Then the port is free for the next one.
        if let Some(thread) = self.listens.take() {
            let _ = thread.join();
        }
    }
}

struct Guest(Arc<Desk>);

impl Drop for Guest {
    fn drop(&mut self) {
        self.0.guests.fetch_sub(1, Ordering::AcqRel);
    }
}

fn listen(listener: &TcpListener, desk: &Arc<Desk>) {
    while !desk.stop.load(Ordering::Relaxed) {
        let Ok((stream, _)) = listener.accept() else {
            std::thread::sleep(LOOK);
            continue;
        };
        if desk.guests.fetch_add(1, Ordering::AcqRel) >= GUESTS {
            desk.guests.fetch_sub(1, Ordering::AcqRel);
            continue;
        }
        let guest = Guest(Arc::clone(desk));
        let thread = std::thread::Builder::new().name("control-guest".into());
        let _ = thread.spawn(move || {
            let _ = serve(stream, &guest.0);
        });
    }
}

/// Status, further lines, and the content.
struct Reply(&'static str, &'static str, String);

fn serve(mut stream: TcpStream, desk: &Desk) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_write_timeout(Some(TIME))?;
    let until = Instant::now() + TIME;
    let Reply(status, lines, body) = reply(&mut stream, desk, until)?;
    let length = body.len();
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/xml; charset=utf-8\r\n\
         Content-Length: {length}\r\nConnection: close\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n{lines}\r\n{body}"
    )?;
    stream.flush()?;
    stream.shutdown(std::net::Shutdown::Write)?;
    // What it still sends is read, or Windows would throw the answer away.
    let mut rest = [0; 1024];
    stream.set_read_timeout(Some(LOOK))?;
    for _ in 0..32 {
        if !stream.read(&mut rest).is_ok_and(|n| n > 0) {
            break;
        }
    }
    Ok(())
}

/// More bytes behind those that are there.
fn more(stream: &mut TcpStream, bytes: &mut Vec<u8>, until: Instant) -> io::Result<()> {
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    stream.set_read_timeout(Some(left))?;
    let mut piece = [0; 2048];
    match stream.read(&mut piece)? {
        0 => Err(io::ErrorKind::UnexpectedEof.into()),
        n => {
            bytes.extend(&piece[..n]);
            Ok(())
        }
    }
}

fn reply(stream: &mut TcpStream, desk: &Desk, until: Instant) -> io::Result<Reply> {
    let mut bytes = Vec::new();
    let end = loop {
        if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            break end;
        }
        if bytes.len() > HEAD {
            return Ok(Reply("431 Too Large", "", String::new()));
        }
        more(stream, &mut bytes, until)?;
    };
    let length = match allowed(&bytes[..end], desk) {
        Ok(length) => length,
        Err(reply) => return Ok(reply),
    };
    let mut body = bytes.split_off(end + 4);
    while body.len() < length {
        more(stream, &mut body, until)?;
    }
    body.truncate(length);
    let order = String::from_utf8(body)
        .map_err(|_| Wrong::Form)
        .and_then(|xml| read(&xml));
    let ok = |body| Ok(Reply("200 OK", "", body));
    let order = match order {
        Ok(order) => order,
        Err(wrong) => return ok(refused(wrong)),
    };
    let (answer, done) = channel();
    let taken = !desk.stop.load(Ordering::Relaxed) && (desk.asked)(Asked { order, answer });
    let done = match taken {
        true => done.recv_timeout(DONE).unwrap_or(Err(NotDone::NotNow)),
        false => Err(NotDone::NotNow),
    };
    ok(answered(&done))
}

/// How long the content is, when all lines before it are as they have to be.
fn allowed(head: &[u8], desk: &Desk) -> Result<usize, Reply> {
    let no = |status| Reply(status, "", String::new());
    let bad = || no("400 Bad Request");
    let head = std::str::from_utf8(head).map_err(|_| bad())?;
    let mut lines = head.split("\r\n");
    let first: Vec<&str> = lines.next().unwrap_or_default().split(' ').collect();
    let mut all = Vec::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or_else(bad)?;
        let name = name.to_ascii_lowercase();
        if name.is_empty() || name.bytes().any(|b| b.is_ascii_whitespace()) {
            return Err(bad());
        }
        // Nothing that is looked at here can be there twice.
        if all.iter().any(|(n, _)| *n == name) {
            return Err(bad());
        }
        all.push((name, value.trim()));
    }
    let get = |name: &str| all.iter().find(|(n, _)| n == name).map(|(_, v)| *v);
    // A page in a browser that was led here has another name, or says where it comes from.
    let port = desk.port;
    let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !get("host").is_some_and(|h| hosts.iter().any(|own| own.eq_ignore_ascii_case(h))) {
        return Err(no("421 Misdirected Request"));
    }
    let from_page = |name: &str| {
        ["origin", "referer", "cookie"].contains(&name) || name.starts_with("sec-fetch-")
    };
    if all.iter().any(|(name, _)| from_page(name)) {
        return Err(no("403 Forbidden"));
    }
    if !get("authorization").is_some_and(|a| has_token(a, &desk.token)) {
        let lines = "WWW-Authenticate: Basic realm=\"Viewer\"\r\n";
        return Err(Reply("401 Unauthorized", lines, String::new()));
    }
    match first[..] {
        ["POST", "/" | "/RPC2" | "/rpc2", "HTTP/1.1" | "HTTP/1.0"] => {}
        [_, "/" | "/RPC2" | "/rpc2", _] => return Err(no("405 Method Not Allowed")),
        _ => return Err(no("404 Not Found")),
    }
    let kind = get("content-type").unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim();
    if !["text/xml", "application/xml"].contains(&kind) {
        return Err(no("415 Unsupported Media Type"));
    }
    let length = get("content-length").filter(|_| get("transfer-encoding").is_none());
    let length = length.filter(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit()));
    match length.map(str::parse::<usize>) {
        Some(Ok(length)) if length <= BODY => Ok(length),
        Some(_) => Err(no("413 Content Too Large")),
        None => Err(no("411 Length Required")),
    }
}

/// `Bearer TOKEN`, or the token as the password of any user, which more programs can do.
fn has_token(line: &str, token: &str) -> bool {
    let Some((kind, value)) = line.split_once(' ') else {
        return false;
    };
    let value = value.trim();
    let same = |given: &[u8]| bool::from(given.ct_eq(token.as_bytes()));
    if kind.eq_ignore_ascii_case("bearer") {
        return same(value.as_bytes());
    }
    let both = base64::engine::general_purpose::STANDARD.decode(value);
    kind.eq_ignore_ascii_case("basic")
        && both.is_ok_and(|both| {
            let at = both.iter().position(|b| *b == b':');
            at.is_some_and(|at| same(&both[at + 1..]))
        })
}
