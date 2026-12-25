//! One GET, and where it leads.

#[cfg(feature = "fuzzing")]
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};

use crate::address::{Address, is_public};
use crate::line::{LOOK, Line, Patience, why};
use crate::trust::{Pin, Sha256, pinned};
use crate::{Error, Limits, Result};

const REDIRECTS: usize = 5;
/// Of all lines before the content.
const HEAD: u64 = 64 << 10;
/// Of the addresses of one server.
const TRIES: usize = 4;
/// How often the free space is looked at.
const SPACE: u64 = 16 << 20;

/// For servers that ask for it. Goes only to the server that was typed.
#[derive(Clone)]
pub struct Login {
    pub user: String,
    pub password: String,
}

impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Login(..)")
    }
}

/// An address of a server: what it is judged by, and where to connect. Both are the same but
/// for the tests.
pub(crate) struct Place {
    pub ip: IpAddr,
    pub at: SocketAddr,
}

pub(crate) type Resolve = fn(&str, u16) -> io::Result<Vec<Place>>;

pub(crate) fn resolve(host: &str, port: u16) -> io::Result<Vec<Place>> {
    let all = (host, port).to_socket_addrs()?;
    Ok(all.map(|at| Place { ip: at.ip(), at }).collect())
}

/// What is said to the server beside the address, and who it has to be.
#[derive(Clone, Copy)]
pub struct Ask<'a> {
    /// Kinds of content, as in a line of HTTP.
    pub accept: &'a str,
    /// The certificate that somebody has compared and confirmed, instead of one that the
    /// system trusts.
    pub pin: Option<Sha256>,
}

impl Default for Ask<'_> {
    fn default() -> Self {
        Self {
            accept: "application/dicom, application/zip, */*;q=0.5",
            pin: None,
        }
    }
}

/// What the server says about its answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct About {
    /// `Content-Type`, as it was written.
    pub kind: String,
    /// A warning says that there is more than this (PS3.18, 8.3.4.4).
    pub more: bool,
}

/// Takes the content.
pub trait Sink: Write {
    /// Before the first byte. An error ends it all.
    fn begin(&mut self, _: &About) -> io::Result<()> {
        Ok(())
    }
}

impl Sink for std::fs::File {}
impl Sink for Vec<u8> {}

/// What to fetch, and how.
pub struct Fetch<'a> {
    pub address: &'a Address,
    pub login: Option<&'a Login>,
    pub ask: Ask<'a>,
    /// The person has agreed to an address without protection.
    pub plain: bool,
    /// Only this server is asked, with the same protection and port, wherever it passes on to.
    pub stays: bool,
    pub limits: Limits,
    /// Bytes free on the drive of the file.
    pub free: &'a dyn Fn() -> io::Result<u64>,
    pub cancel: &'a AtomicBool,
    /// Bytes that are there, and all of them if the server says so.
    pub progress: &'a dyn Fn(u64, Option<u64>),
}

/// How a zip file begins.
const ZIP: &[u8] = b"PK\x03\x04";

struct Head {
    status: u16,
    lines: Vec<(String, String)>,
}

impl Head {
    /// `None` also when it is there with different values.
    fn get(&self, name: &str) -> Result<Option<&str>> {
        let mut all = self
            .lines
            .iter()
            .filter(|l| l.0 == name)
            .map(|l| l.1.as_str());
        let first = all.next();
        match all.all(|other| Some(other) == first) {
            true => Ok(first),
            false => Err(Error::Http),
        }
    }
}

trait Stream: Read + Write {}
impl<T: Read + Write> Stream for T {}

impl Fetch<'_> {
    /// Writes the answer into `out` and gives its size.
    pub fn run(&self, out: &mut dyn Sink) -> Result<u64> {
        let roots = match self.address.secure {
            _ if self.ask.pin.is_some() => RootCertStore::empty(),
            true => system_roots()?,
            // For a redirect to a protected address.
            false => system_roots().unwrap_or_else(|_| RootCertStore::empty()),
        };
        self.run_with(out, resolve, roots)
    }

    pub(crate) fn run_with(
        &self,
        out: &mut dyn Sink,
        resolve: Resolve,
        roots: RootCertStore,
    ) -> Result<u64> {
        if self.ask.accept.bytes().any(|b| b.is_ascii_control()) {
            return Err(Error::Http);
        }
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let tls = match self.ask.pin {
            Some(pin) => pinned(provider, Pin::Is(pin))?,
            None => ClientConfig::builder_with_provider(provider)
                .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
                .map_err(|_| Error::Tls)?
                .with_root_certificates(roots)
                .with_no_client_auth(),
        };
        let tls = Arc::new(tls);
        let patience = Patience {
            cancel: self.cancel,
            until: Instant::now() + self.limits.total,
            idle: self.limits.idle,
            slow: self.limits.slow,
        };
        let mut address = self.address.clone();
        let mut was_public = false;
        for hop in 0..=REDIRECTS {
            // Without protection nobody can tell whose certificate it is.
            if !address.secure && (!self.plain || self.ask.pin.is_some()) {
                return Err(match hop {
                    0 => Error::NotProtected,
                    _ => Error::RedirectNotProtected,
                });
            }
            let (tcp, ip) = connect(
                &address,
                was_public,
                resolve,
                self.limits.connect,
                &patience,
            )?;
            was_public |= is_public(ip);
            let line = Line::new(tcp, patience).map_err(|_| Error::NotReached)?;
            let mut stream: Box<dyn Stream + '_> = match address.secure {
                false => Box::new(line),
                true => {
                    let name = ServerName::try_from(address.host.clone());
                    let name = name.map_err(|_| Error::Address)?;
                    let session = ClientConnection::new(Arc::clone(&tls), name);
                    Box::new(StreamOwned::new(session.map_err(|_| Error::Tls)?, line))
                }
            };
            self.ask(&mut stream, &address).map_err(|e| match why(e) {
                Error::CutOff if address.secure => Error::Tls,
                e => e,
            })?;
            let mut stream = BufReader::with_capacity(64 << 10, stream);
            let head = head(&mut stream)?;
            match head.status {
                200 => return self.content(&head, address.secure, &mut stream, out, &patience),
                301 | 302 | 303 | 307 | 308 => {
                    let to = head.get("location")?.ok_or(Error::Http)?;
                    let next = address.join(to)?;
                    if address.secure && !next.secure {
                        return Err(Error::RedirectNotProtected);
                    }
                    if self.stays && !next.same_server(self.address) {
                        return Err(Error::RedirectElsewhere);
                    }
                    address = next;
                }
                401 | 403 | 407 => return Err(Error::Login),
                204 => return Err(Error::Empty),
                other => return Err(Error::Status(other)),
            }
        }
        Err(Error::Redirects)
    }

    fn ask(&self, to: &mut impl Write, address: &Address) -> io::Result<()> {
        let mut text = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Viewer\r\nAccept: {}\r\n\
             Accept-Encoding: identity\r\nConnection: close\r\n",
            address.path,
            address.authority(),
            self.ask.accept,
        );
        if let Some(login) = self.login.filter(|_| address.same_server(self.address)) {
            let both = format!("{}:{}", login.user, login.password);
            text += &format!("Authorization: Basic {}\r\n", base64(both.as_bytes()));
        }
        text += "\r\n";
        to.write_all(text.as_bytes())?;
        to.flush()
    }

    fn content(
        &self,
        head: &Head,
        secure: bool,
        from: &mut impl BufRead,
        out: &mut dyn Sink,
        patience: &Patience,
    ) -> Result<u64> {
        let lower = |name| Ok::<_, Error>(head.get(name)?.map(str::to_ascii_lowercase));
        if lower("content-encoding")?.is_some_and(|e| e != "identity") {
            return Err(Error::Http);
        }
        if lower("content-type")?.is_some_and(|t| t.starts_with("text/html")) {
            return Err(Error::WebPage);
        }
        let chunked = match lower("transfer-encoding")?.as_deref() {
            None => false,
            Some("chunked") => true,
            Some(_) => return Err(Error::Http),
        };
        let length = match head.get("content-length")? {
            Some(n) if !chunked => {
                let digits = !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
                Some(
                    n.parse::<u64>()
                        .ok()
                        .filter(|_| digits)
                        .ok_or(Error::Http)?,
                )
            }
            _ => None,
        };
        if length.is_some_and(|n| n > self.limits.download) {
            return Err(Error::TooLarge(self.limits.download));
        }
        let warning = head.lines.iter().filter(|l| l.0 == "warning");
        let about = About {
            kind: head.get("content-type")?.unwrap_or_default().to_owned(),
            more: warning.into_iter().any(|l| l.1.starts_with("299")),
        };
        out.begin(&about).map_err(Error::disk)?;
        let mut sink = Filling {
            fetch: self,
            out,
            patience,
            length,
            there: 0,
            look: 0,
            first: Vec::new(),
        };
        sink.room(length.unwrap_or(0))?;
        match (chunked, length) {
            (true, _) => loop {
                let line = line(from, &mut 256)?;
                let size = line.split(';').next().unwrap_or_default().trim();
                let digits = !size.is_empty() && size.bytes().all(|b| b.is_ascii_hexdigit());
                let size = u64::from_str_radix(size, 16).ok().filter(|_| digits);
                match size.ok_or(Error::Http)? {
                    0 => break,
                    size => sink.exactly(from, size)?,
                }
                if !self::line(from, &mut 16)?.is_empty() {
                    return Err(Error::Http);
                }
            },
            (false, Some(length)) => sink.exactly(from, length)?,
            // To the end of the connection. With TLS its end is signed. Without, only a zip file
            // shows that it is whole: its list of files is the last thing in it.
            (false, None) => {
                while sink.some(from, u64::MAX)? > 0 {}
                if !secure && sink.there > 0 && !sink.first.starts_with(ZIP) {
                    return Err(Error::NoLength);
                }
            }
        }
        let there = sink.there;
        out.flush().map_err(Error::disk)?;
        match there {
            0 => Err(Error::Empty),
            n => Ok(n),
        }
    }
}

/// The name is looked up once, and what is judged is what is connected to.
pub(crate) fn connect(
    address: &Address,
    was_public: bool,
    resolve: Resolve,
    time: Duration,
    patience: &Patience,
) -> Result<(TcpStream, IpAddr)> {
    let (sender, answer) = channel();
    let (host, port) = (address.host.clone(), address.port);
    // Neither can be cancelled, so they are left behind instead.
    let work = move || {
        let places = match resolve(&host, port) {
            Ok(places) if !places.is_empty() => places,
            _ => return Err(Error::NoServer),
        };
        if was_public && places.iter().any(|p| !is_public(p.ip)) {
            return Err(Error::RedirectInside);
        }
        for place in places.iter().take(TRIES) {
            if let Ok(tcp) = TcpStream::connect_timeout(&place.at, time) {
                return Ok((tcp, place.ip));
            }
        }
        Err(Error::NotReached)
    };
    std::thread::Builder::new()
        .name("fetch-connect".into())
        .spawn(move || sender.send(work()))
        .map_err(Error::Io)?;
    let until = Instant::now() + time;
    loop {
        match answer.recv_timeout(LOOK) {
            Ok(result) => return result,
            Err(RecvTimeoutError::Disconnected) => return Err(Error::NotReached),
            Err(RecvTimeoutError::Timeout) => {}
        }
        patience.check().map_err(|e| why(io::Error::other(e)))?;
        if Instant::now() > until {
            return Err(Error::NotReached);
        }
    }
}

struct Filling<'a> {
    fetch: &'a Fetch<'a>,
    out: &'a mut dyn Sink,
    patience: &'a Patience<'a>,
    length: Option<u64>,
    there: u64,
    /// When to look at the free space again.
    look: u64,
    /// The first bytes.
    first: Vec<u8>,
}

impl Filling<'_> {
    fn room(&mut self, more: u64) -> Result<()> {
        let free = (self.fetch.free)().map_err(Error::disk)?;
        self.look = self.there + SPACE;
        match free >= self.fetch.limits.free.saturating_add(more) {
            true => Ok(()),
            false => Err(Error::DiskFull),
        }
    }

    fn some(&mut self, from: &mut impl BufRead, most: u64) -> Result<u64> {
        // What is in the buffer already does not go through the line.
        self.patience
            .check()
            .map_err(|e| why(io::Error::other(e)))?;
        let piece = from.fill_buf().map_err(why)?;
        let n = piece.len().min(usize::try_from(most).unwrap_or(usize::MAX));
        if self.there + n as u64 > self.fetch.limits.download {
            return Err(Error::TooLarge(self.fetch.limits.download));
        }
        self.out.write_all(&piece[..n]).map_err(Error::disk)?;
        let more = ZIP.len().saturating_sub(self.first.len()).min(n);
        self.first.extend(&piece[..more]);
        from.consume(n);
        self.there += n as u64;
        if self.there >= self.look {
            self.room(SPACE)?;
        }
        (self.fetch.progress)(self.there, self.length);
        Ok(n as u64)
    }

    fn exactly(&mut self, from: &mut impl BufRead, size: u64) -> Result<()> {
        let mut left = size;
        while left > 0 {
            match self.some(from, left)? {
                0 => return Err(Error::CutOff),
                n => left -= n,
            }
        }
        Ok(())
    }
}

fn system_roots() -> Result<RootCertStore> {
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    match roots.is_empty() {
        true => Err(Error::Certificate),
        false => Ok(roots),
    }
}

/// A line without its end. `left` is what it and those after it may have.
fn line(from: &mut impl BufRead, left: &mut u64) -> Result<String> {
    let mut bytes = Vec::new();
    let n = from
        .take(*left)
        .read_until(b'\n', &mut bytes)
        .map_err(why)?;
    *left -= n as u64;
    if bytes.pop() != Some(b'\n') {
        return Err(match *left {
            0 => Error::Http,
            _ => Error::CutOff,
        });
    }
    if bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    String::from_utf8(bytes).map_err(|_| Error::Http)
}

fn head(from: &mut impl BufRead) -> Result<Head> {
    let mut left = HEAD;
    loop {
        let first = line(from, &mut left)?;
        let mut words = first.splitn(3, ' ');
        let version = words.next().unwrap_or_default();
        let status = words.next().filter(|s| s.len() == 3);
        let status = status
            .and_then(|s| s.parse::<u16>().ok())
            .filter(|s| *s >= 100);
        if !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
            return Err(Error::Http);
        }
        let status = status.ok_or(Error::Http)?;
        let mut lines = Vec::new();
        loop {
            let line = line(from, &mut left)?;
            if line.is_empty() {
                break;
            }
            let (name, value) = line.split_once(':').ok_or(Error::Http)?;
            // No white space before the colon, and no lines that go on.
            if name.is_empty() || name.bytes().any(|b| b.is_ascii_whitespace()) {
                return Err(Error::Http);
            }
            lines.push((name.to_ascii_lowercase(), value.trim().to_owned()));
        }
        // "Continue" and the like come before the answer.
        if status >= 200 {
            return Ok(Head { status, lines });
        }
    }
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for three in bytes.chunks(3) {
        let at = |i: usize| u32::from(three.get(i).copied().unwrap_or(0));
        let n = at(0) << 16 | at(1) << 8 | at(2);
        for i in 0..4 {
            out.push(match i <= three.len() {
                true => LETTERS[(n >> (18 - 6 * i) & 63) as usize].into(),
                false => '=',
            });
        }
    }
    out
}

/// What servers answer, without a connection: the first line of `data` is the address that was
/// typed, and behind it come the bytes of one server after another. `out` has to be empty.
#[cfg(feature = "fuzzing")]
pub fn fuzz(data: &[u8], out: &mut File) {
    let Some(end) = data.iter().position(|b| *b == b'\n') else {
        return;
    };
    let typed = std::str::from_utf8(&data[..end]).map(str::parse::<Address>);
    let Ok(Ok(typed)) = typed else { return };
    let login = Login {
        user: "somebody".into(),
        password: "secret".into(),
    };
    let cancel = AtomicBool::new(false);
    let fetch = Fetch {
        address: &typed,
        login: Some(&login),
        ask: Ask::default(),
        plain: true,
        stays: false,
        limits: Limits {
            download: 1 << 20,
            ..Limits::default()
        },
        free: &|| Ok(1 << 40),
        cancel: &cancel,
        progress: &|there, _| assert!(there <= data.len() as u64),
    };
    let patience = Patience {
        cancel: &cancel,
        until: Instant::now() + fetch.limits.total,
        idle: fetch.limits.idle,
        slow: fetch.limits.slow,
    };
    let mut address = typed.clone();
    let mut stream = &data[end + 1..];
    for _ in 0..=REDIRECTS {
        let mut asked = Vec::new();
        fetch.ask(&mut asked, &address).unwrap();
        let asked = String::from_utf8(asked).unwrap();
        // Nothing of an address becomes a line of its own, and only one server gets the login.
        let same = address.same_server(&typed);
        assert_eq!(asked.contains("\r\nAuthorization: "), same);
        assert_eq!(asked.matches('\n').count(), 7 + usize::from(same));
        assert!(
            asked
                .bytes()
                .all(|b| matches!(b, b'\r' | b'\n' | b' '..=b'~'))
        );
        assert!(asked.split("\r\n").next().unwrap().split(' ').count() == 3);
        let Ok(head) = head(&mut stream) else { return };
        match head.status {
            200 => {
                if let Ok(n) = fetch.content(&head, address.secure, &mut stream, out, &patience) {
                    assert!(n > 0 && out.metadata().unwrap().len() == n);
                }
                return;
            }
            300..400 => match head.get("location") {
                Ok(Some(to)) => match address.join(to) {
                    Ok(next) => address = next,
                    Err(_) => return,
                },
                _ => return,
            },
            _ => return,
        }
    }
}

#[cfg(test)]
#[test]
fn base64_of_the_rfc() {
    // RFC 4648, 10, and RFC 7617, 2.
    for (text, expected) in [
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foobar", "Zm9vYmFy"),
        ("Aladdin:open sesame", "QWxhZGRpbjpvcGVuIHNlc2FtZQ=="),
    ] {
        assert_eq!(base64(text.as_bytes()), expected);
    }
}
