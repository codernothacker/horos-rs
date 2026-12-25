//! Servers of our own on this computer, which say what a test wants them to say.

use super::client::Place;
use super::*;
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{RootCertStore, ServerConfig, ServerConnection, StreamOwned};
use std::fs::File;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The connection ends without the word that it does, as when somebody cuts it.
const CUT: &[u8] = b"cut";

/// Gives each answer to one connection, and tells what was asked.
fn serve(answers: Vec<Vec<u8>>, tls: Option<Arc<ServerConfig>>) -> (SocketAddr, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    let (sender, asked) = channel();
    std::thread::spawn(move || {
        for answer in answers {
            let Ok((tcp, _)) = listener.accept() else {
                return;
            };
            match &tls {
                None => talk(tcp, &answer, &sender),
                Some(config) => {
                    let session = ServerConnection::new(Arc::clone(config)).unwrap();
                    let mut stream = StreamOwned::new(session, tcp);
                    talk(&mut stream, &answer, &sender);
                    if !answer.ends_with(CUT) {
                        stream.conn.send_close_notify();
                    }
                    let _ = stream.flush();
                }
            }
        }
    });
    (at, asked)
}

fn talk(mut stream: impl Read + Write, answer: &[u8], asked: &std::sync::mpsc::Sender<String>) {
    let (mut text, mut byte) = (Vec::new(), [0]);
    while !text.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(1) => text.push(byte[0]),
            _ => return,
        }
    }
    let _ = asked.send(String::from_utf8(text).unwrap());
    let _ = stream.write_all(answer).and_then(|()| stream.flush());
}

fn plain(at: SocketAddr) -> Address {
    format!("http://{at}/a?id=PATIENT").parse().unwrap()
}

fn limits() -> Limits {
    Limits {
        download: 1 << 20,
        unpacked: 1 << 20,
        files: 100,
        free: 1 << 10,
        connect: Duration::from_secs(10),
        idle: Duration::from_secs(20),
        slow: (Duration::from_secs(20), 1),
        total: Duration::from_secs(60),
    }
}

fn no_places(host: &str, port: u16) -> io::Result<Vec<Place>> {
    let all = (host, port).to_socket_addrs()?;
    Ok(all.map(|at| Place { ip: at.ip(), at }).collect())
}

struct Asked<'a> {
    address: &'a Address,
    login: Option<&'a Login>,
    ask: Ask<'a>,
    plain: bool,
    stays: bool,
    limits: Limits,
    cancel: &'a AtomicBool,
    resolve: fn(&str, u16) -> io::Result<Vec<Place>>,
    roots: RootCertStore,
}

impl<'a> Asked<'a> {
    fn new(address: &'a Address) -> Self {
        static NO: AtomicBool = AtomicBool::new(false);
        Self {
            address,
            login: None,
            ask: Ask::default(),
            plain: true,
            stays: false,
            limits: limits(),
            cancel: &NO,
            resolve: no_places,
            roots: RootCertStore::empty(),
        }
    }

    fn run(self) -> Result<Vec<u8>> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file");
        let mut out = File::create(&path).unwrap();
        let fetch = Fetch {
            address: self.address,
            login: self.login,
            ask: self.ask,
            plain: self.plain,
            stays: self.stays,
            limits: self.limits,
            free: &|| Ok(1 << 30),
            cancel: self.cancel,
            progress: &|_, _| {},
        };
        let size = fetch.run_with(&mut out, self.resolve, self.roots)?;
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(size, bytes.len() as u64);
        Ok(bytes)
    }
}

fn answer(text: &str) -> Result<Vec<u8>> {
    let (at, _) = serve(vec![text.as_bytes().to_vec()], None);
    Asked::new(&plain(at)).run()
}

#[test]
fn answers() {
    let ok = "HTTP/1.1 200 OK\r\n";
    for text in [
        "Content-Length: 5\r\n\r\nhello",
        "content-length:5\r\nContent-Length: 5\r\n\r\nhello and more",
        "Transfer-Encoding: chunked\r\n\r\n2\r\nhe\r\n3;x=y\r\nllo\r\n0\r\n\r\n",
        // A length beside it is passed over.
        "Transfer-Encoding: Chunked\r\nContent-Length: 1\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
    ] {
        assert_eq!(answer(&format!("{ok}{text}")).unwrap(), b"hello", "{text}");
    }
    let before = "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
    assert_eq!(answer(before).unwrap(), b"hello");

    let why = |text: &str| answer(text).unwrap_err();
    let more = |text: &str| why(&format!("{ok}{text}"));
    assert!(matches!(
        more("Content-Length: 6\r\n\r\nhello"),
        Error::CutOff
    ));
    assert!(matches!(more("Content-Length: 0\r\n\r\n"), Error::Empty));
    assert!(matches!(
        more("Content-Length: 99999999\r\n\r\n"),
        Error::TooLarge(_)
    ));
    assert!(matches!(
        more("Content-Length: +5\r\n\r\nhello"),
        Error::Http
    ));
    assert!(matches!(
        more("Content-Length: 5\r\nContent-Length: 4\r\n\r\nhello"),
        Error::Http
    ));
    assert!(matches!(
        more("Content-Encoding: gzip\r\n\r\nhello"),
        Error::Http
    ));
    assert!(matches!(
        more("Content-Type: text/html\r\n\r\n<html>"),
        Error::WebPage
    ));
    assert!(matches!(
        more("Transfer-Encoding: gzip, chunked\r\n\r\n"),
        Error::Http
    ));
    for chunks in [
        "zz\r\n",
        "-1\r\n",
        "ffffffffffffffffff\r\n",
        "2\r\nhello\r\n",
    ] {
        let text = format!("Transfer-Encoding: chunked\r\n\r\n{chunks}");
        assert!(matches!(more(&text), Error::Http), "{chunks}");
    }
    // Nobody can tell whether something is missing at the end. A zip file shows it itself.
    assert!(matches!(more("\r\nhello"), Error::NoLength));
    assert!(matches!(more("\r\nPK"), Error::NoLength));
    let zip = "PK\u{3}\u{4} and so on";
    assert_eq!(answer(&format!("{ok}\r\n{zip}")).unwrap(), zip.as_bytes());
    // Without its last piece it is not whole.
    let cut = "Transfer-Encoding: chunked\r\n\r\n2\r\nhe\r\n";
    assert!(matches!(more(cut), Error::CutOff));
    // More than was allowed, without a word about it.
    let long = "x".repeat((1 << 20) + 1);
    assert!(matches!(more(&format!("\r\n{long}")), Error::TooLarge(_)));
    let chunk = format!("Transfer-Encoding: chunked\r\n\r\n100001\r\n{long}\r\n0\r\n\r\n");
    assert!(matches!(more(&chunk), Error::TooLarge(_)));
    assert!(matches!(
        more(&format!("X: {}\r\n\r\n", "x".repeat(70_000))),
        Error::Http
    ));

    assert!(matches!(why("HTTP/1.1 404 No\r\n\r\n"), Error::Status(404)));
    assert!(matches!(why("HTTP/1.1 401 No\r\n\r\n"), Error::Login));
    assert!(matches!(why("HTTP/1.1 302 No\r\n\r\n"), Error::Http));
    assert!(matches!(why("SSH-2.0-x\r\n\r\n"), Error::Http));
    assert!(matches!(why(""), Error::CutOff));
    let all = [why("HTTP/1.1 404 PATIENT\r\n\r\n"), why("")];
    assert!(!format!("{all:?} {}", all[0]).contains("PATIENT"));
}

#[test]
fn what_is_asked() {
    let ok = || b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\nx".to_vec();
    let (at, asked) = serve(vec![ok(), ok()], None);
    let address = plain(at);
    Asked::new(&address).run().unwrap();
    let text = asked.recv().unwrap();
    assert!(text.starts_with(&format!("GET /a?id=PATIENT HTTP/1.1\r\nHost: {at}\r\n")));
    assert!(!text.contains("Authorization"));
    let login = Login {
        user: "Aladdin".into(),
        password: "open sesame".into(),
    };
    let ask = Asked {
        login: Some(&login),
        ..Asked::new(&address)
    };
    ask.run().unwrap();
    let text = asked.recv().unwrap();
    assert!(text.contains("\r\nAuthorization: Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ==\r\n"));
    assert!(!format!("{login:?}").contains("sesame"));

    // Without a word of the person nothing goes out.
    let ask = Asked {
        plain: false,
        ..Asked::new(&address)
    };
    assert!(matches!(ask.run(), Err(Error::NotProtected)));
}

fn moved(to: &str) -> Vec<u8> {
    format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n").into_bytes()
}

#[test]
fn passed_on() {
    let ok = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_vec();
    let (end, asked) = serve(vec![ok.clone()], None);
    let (at, first) = serve(vec![moved("b/c"), moved(&format!("http://{end}/d"))], None);
    let address = plain(at);
    let login = Login {
        user: "u".into(),
        password: "p".into(),
    };
    let ask = Asked {
        login: Some(&login),
        ..Asked::new(&address)
    };
    assert_eq!(ask.run().unwrap(), b"hello");
    first.recv().unwrap();
    let same = first.recv().unwrap();
    assert!(same.starts_with("GET /b/c ") && same.contains("Authorization"));
    // Another server does not get the password.
    let other = asked.recv().unwrap();
    assert!(other.starts_with("GET /d ") && !other.contains("Authorization"));

    let (at, _) = serve(vec![moved("/again"); 10], None);
    assert!(matches!(
        Asked::new(&plain(at)).run(),
        Err(Error::Redirects)
    ));
    let (at, _) = serve(vec![moved("file:///etc/passwd")], None);
    assert!(matches!(Asked::new(&plain(at)).run(), Err(Error::Scheme)));
}

/// What asks a node goes to the node alone.
#[test]
fn passed_on_within_one_server() {
    let ok = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_vec();
    let run = |to: &str| {
        let (at, _) = serve(vec![moved(to), ok.clone()], None);
        let address = plain(at);
        let ask = Asked {
            stays: true,
            ..Asked::new(&address)
        };
        ask.run()
    };
    assert_eq!(run("/b?c").unwrap(), b"hello");
    let (other, asked) = serve(vec![ok.clone()], None);
    let port = other.port();
    // Another port, another name of the same computer, and another protection.
    for to in [
        format!("http://{other}/"),
        format!("http://localhost:{port}/"),
        format!("https://{other}/"),
    ] {
        assert!(matches!(run(&to), Err(Error::RedirectElsewhere)), "{to}");
    }
    assert!(asked.try_recv().is_err());
}

/// Where the names of the test below lead.
static LISTENING: Mutex<Option<SocketAddr>> = Mutex::new(None);

fn places(host: &str, _: u16) -> io::Result<Vec<Place>> {
    let at = LISTENING.lock().unwrap().unwrap();
    let ip: &[&str] = match host {
        "public.example" => &["8.8.8.8"],
        "other.example" => &["1.1.1.1"],
        "inside.example" => &["10.0.0.7"],
        "both.example" => &["8.8.4.4", "127.0.0.1"],
        _ => &["127.0.0.1"],
    };
    let ip = ip.iter().map(|ip| ip.parse().unwrap());
    Ok(ip.map(|ip| Place { ip, at }).collect())
}

#[test]
fn from_outside_to_inside() {
    let ok = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_vec();
    let run = |from: &str, to: &[&str]| {
        let mut answers: Vec<_> = to
            .iter()
            .map(|to| moved(&format!("http://{to}/")))
            .collect();
        answers.push(ok.clone());
        *LISTENING.lock().unwrap() = Some(serve(answers, None).0);
        let address = format!("http://{from}/").parse().unwrap();
        let ask = Asked {
            resolve: places,
            ..Asked::new(&address)
        };
        ask.run()
    };
    assert_eq!(run("inside.example", &[]).unwrap(), b"hello");
    assert_eq!(run("inside.example", &["localhost"]).unwrap(), b"hello");
    assert_eq!(
        run("inside.example", &["public.example"]).unwrap(),
        b"hello"
    );
    assert_eq!(run("public.example", &["other.example"]).unwrap(), b"hello");
    for to in [
        "inside.example",
        "127.0.0.1",
        "both.example",
        "169.254.169.254",
    ] {
        let refused = run("public.example", &[to]);
        assert!(matches!(refused, Err(Error::RedirectInside)), "{to}");
    }
    // It does not help to go a longer way.
    let refused = run("inside.example", &["public.example", "inside.example"]);
    assert!(matches!(refused, Err(Error::RedirectInside)));
}

fn certificate(name: &str) -> (Arc<ServerConfig>, RootCertStore) {
    let made = rcgen::generate_simple_self_signed([name.to_owned()]).unwrap();
    let cert = made.cert.der().clone();
    let key = PrivatePkcs8KeyDer::from(made.signing_key.serialize_der());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.clone()], PrivateKeyDer::Pkcs8(key))
        .unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(cert).unwrap();
    (Arc::new(config), roots)
}

#[test]
fn protected() {
    let ok = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_vec();
    let (config, roots) = certificate("localhost");
    let start = |answer: Vec<u8>| {
        let port = serve(vec![answer], Some(Arc::clone(&config))).0.port();
        format!("https://localhost:{port}/")
            .parse::<Address>()
            .unwrap()
    };
    // Windows may try ::1 first, where nobody listens.
    let address = start(ok.clone());
    let ask = |address, roots: &RootCertStore| Asked {
        plain: false,
        roots: roots.clone(),
        ..Asked::new(address)
    };
    assert_eq!(ask(&address, &roots).run().unwrap(), b"hello");
    // Without a length the end is what the server has signed.
    let bare = "HTTP/1.1 200 OK\r\n\r\nhello";
    let address = start(bare.into());
    assert_eq!(ask(&address, &roots).run().unwrap(), b"hello");
    let address = start([bare.as_bytes(), CUT].concat());
    assert!(matches!(ask(&address, &roots).run(), Err(Error::CutOff)));
    // Not known to this computer, or for another name.
    let address = start(ok.clone());
    let (_, others) = certificate("localhost");
    assert!(matches!(
        ask(&address, &others).run(),
        Err(Error::Certificate)
    ));
    let port = start(ok.clone()).port;
    let address = format!("https://127.0.0.1:{port}/").parse().unwrap();
    assert!(matches!(
        ask(&address, &roots).run(),
        Err(Error::Certificate)
    ));
    // The protection is not given up on the way, not even when http was agreed to.
    let address = start(moved("http://localhost/"));
    let refused = Asked {
        plain: true,
        ..ask(&address, &roots)
    };
    assert!(matches!(refused.run(), Err(Error::RedirectNotProtected)));
    // A server that does not know TLS.
    let (at, _) = serve(vec![ok], None);
    let address = format!("https://{at}/").parse().unwrap();
    let limits = Limits {
        idle: Duration::from_millis(300),
        ..limits()
    };
    let refused = Asked {
        limits,
        ..ask(&address, &roots)
    };
    assert!(refused.run().is_err());
}

#[test]
fn a_certificate_that_was_confirmed() {
    let ok = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_vec();
    let made = |answers: Vec<Vec<u8>>| {
        // For another name: only the certificate itself counts.
        let (config, _) = certificate("somebody");
        let (at, asked) = serve(answers, Some(config));
        let address: Address = format!("https://{at}/").parse().unwrap();
        (address, asked)
    };
    static NO: AtomicBool = AtomicBool::new(false);
    let look = |address: &Address| certificate_of(address, Duration::from_secs(10), &NO);

    let (address, asked) = made(vec![ok.clone(), ok.clone(), ok.clone()]);
    let shown = look(&address).unwrap();
    // Nothing was asked of it.
    assert!(asked.try_recv().is_err());
    let pinned = |address, pin| Asked {
        plain: false,
        ask: Ask {
            pin: Some(pin),
            ..Ask::default()
        },
        ..Asked::new(address)
    };
    assert_eq!(pinned(&address, shown).run().unwrap(), b"hello");
    asked.recv().unwrap();
    // Another certificate gets no request, and so no password.
    let mut other = shown;
    other[31] ^= 1;
    let refused = pinned(&address, other).run();
    assert!(matches!(refused, Err(Error::Certificate)));
    assert!(asked.try_recv().is_err());

    // It leads to nobody else, and never out of the protection.
    let (end, _) = serve(vec![ok], None);
    let (address, _) = made(vec![Vec::new(), moved(&format!("http://{end}/"))]);
    let shown = look(&address).unwrap();
    let refused = pinned(&address, shown).run();
    assert!(matches!(refused, Err(Error::RedirectNotProtected)));
    let without = pinned(&plain(end), shown).run();
    assert!(matches!(without, Err(Error::NotProtected)));
    assert!(matches!(look(&plain(end)), Err(Error::NotProtected)));

    // Neither a server without TLS nor one that says nothing is waited for.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let silent = format!("https://{}/", listener.local_addr().unwrap());
    let begun = Instant::now();
    let nothing = certificate_of(&silent.parse().unwrap(), Duration::from_millis(300), &NO);
    assert!(matches!(nothing, Err(Error::TooSlow)));
    assert!(begun.elapsed() < Duration::from_secs(5));
}

#[test]
fn what_the_answer_is() {
    struct Told(Option<About>);
    impl Write for Told {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            assert!(self.0.is_some());
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Sink for Told {
        fn begin(&mut self, about: &About) -> io::Result<()> {
            self.0 = Some(about.clone());
            Ok(())
        }
    }
    let text = "HTTP/1.1 200 OK\r\nContent-Type: Multipart/x; boundary=A\r\nWarning: 299 - \"m\"\r\n\
        Content-Length: 1\r\n\r\nx";
    let (at, asked) = serve(vec![text.into()], None);
    let address = plain(at);
    let fetch = Fetch {
        address: &address,
        login: None,
        ask: Ask {
            accept: "a/b; c=d",
            pin: None,
        },
        plain: true,
        stays: false,
        limits: limits(),
        free: &|| Ok(1 << 30),
        cancel: &AtomicBool::new(false),
        progress: &|_, _| {},
    };
    let mut told = Told(None);
    fetch
        .run_with(&mut told, no_places, RootCertStore::empty())
        .unwrap();
    let about = told.0.unwrap();
    assert_eq!(
        (about.kind.as_str(), about.more),
        ("Multipart/x; boundary=A", true)
    );
    let asked = asked.recv().unwrap();
    assert!(asked.contains("\r\nAccept: a/b; c=d\r\nAccept-Encoding: identity\r\n"));
}

/// One byte after the other, without an end.
fn crawling() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        while let Ok((mut tcp, _)) = listener.accept() {
            std::thread::spawn(move || {
                let _ = tcp.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\n\r\n");
                while tcp.write_all(b"x").is_ok() {
                    std::thread::sleep(Duration::from_millis(20));
                }
            });
        }
    });
    address
}

#[test]
fn nobody_waits_for_ever() {
    // Accepts, and says nothing.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = plain(listener.local_addr().unwrap());
    let quick = Limits {
        idle: Duration::from_millis(300),
        ..limits()
    };
    let begun = Instant::now();
    let ask = Asked {
        limits: quick,
        ..Asked::new(&address)
    };
    assert!(matches!(ask.run(), Err(Error::TooSlow)));

    // One byte after the other: never idle, and never at an end.
    let drip = plain(crawling());
    let address = plain(crawling());
    let ask = Asked {
        limits: Limits {
            slow: (Duration::from_millis(500), 1000),
            total: Duration::from_secs(5),
            ..limits()
        },
        ..Asked::new(&address)
    };
    let slow = Instant::now();
    assert!(matches!(ask.run(), Err(Error::TooSlow)));
    assert!(slow.elapsed() < Duration::from_secs(4));
    // The same is no harm where it is enough.
    let ask = Asked {
        limits: Limits {
            slow: (Duration::from_millis(500), 2),
            total: Duration::from_secs(2),
            ..limits()
        },
        ..Asked::new(&address)
    };
    let enough = Instant::now();
    assert!(matches!(ask.run(), Err(Error::TooSlow)));
    assert!(enough.elapsed() >= Duration::from_secs(2));
    let ask = Asked {
        limits: Limits {
            total: Duration::from_millis(700),
            ..limits()
        },
        ..Asked::new(&drip)
    };
    assert!(matches!(ask.run(), Err(Error::TooSlow)));

    let cancel = Arc::new(AtomicBool::new(false));
    let later = Arc::clone(&cancel);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        later.store(true, Ordering::Relaxed);
    });
    let ask = Asked {
        cancel: &cancel,
        ..Asked::new(&address)
    };
    assert!(matches!(ask.run(), Err(Error::Cancelled)));
    assert!(begun.elapsed() < Duration::from_secs(15));
}

// Zip files

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
    for (name, bytes) in files {
        let options = zip::write::SimpleFileOptions::default();
        out.start_file(*name, options).unwrap();
        out.write_all(bytes).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn unpacked(bytes: &[u8], limits: &Limits) -> (Result<Unpacked>, Vec<(String, Vec<u8>)>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.zip");
    std::fs::write(&path, bytes).unwrap();
    let folder = dir.path().join("deep").join("er");
    std::fs::create_dir_all(&folder).unwrap();
    let no = AtomicBool::new(false);
    let file = File::open(&path).unwrap();
    let done = unpack(file, &folder, limits, &|| Ok(1 << 30), &no, &|_| {});
    // Nothing beside the folder.
    assert_eq!(dir.path().read_dir().unwrap().count(), 2);
    assert_eq!(dir.path().join("deep").read_dir().unwrap().count(), 1);
    let mut all: Vec<_> = folder
        .read_dir()
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    all.sort();
    let name = |p: &std::path::Path| p.file_name().unwrap().to_str().unwrap().to_owned();
    let all = all.iter().map(|p| (name(p), std::fs::read(p).unwrap()));
    (done, all.collect())
}

#[test]
fn names_lead_nowhere() {
    let bytes = zip(&[
        ("../../evil", b"1"),
        ("/etc/evil", b"2"),
        ("C:\\evil", b"3"),
        ("CON", b"4"),
        ("a/b/IM1", b"5"),
        ("a/b/im1", b"6"),
        ("DICOMDIR", b"list"),
        ("__MACOSX/a/._b", b"extra"),
    ]);
    assert!(is_zip(&mut io::Cursor::new(&bytes)).unwrap());
    let (done, files) = unpacked(&bytes, &limits());
    assert_eq!((done.unwrap().skipped, files.len()), (2, 6));
    for (i, (name, bytes)) in files.iter().enumerate() {
        assert_eq!(
            (name.as_str(), bytes[0]),
            (format!("{i:06}").as_str(), b'1' + i as u8)
        );
    }
}

#[test]
fn bombs() {
    // A thousand times smaller than what is in it.
    let bytes = zip(&[("a", &vec![0; 2 << 20])]);
    assert!(bytes.len() < 10_000);
    assert!(matches!(
        unpacked(&bytes, &limits()).0,
        Err(Error::ZipTooLarge(_))
    ));
    // It says that it is small.
    let mut lies = bytes.clone();
    let size = (2_u32 << 20).to_le_bytes();
    while let Some(at) = lies.windows(4).position(|w| w == size) {
        lies[at..at + 4].copy_from_slice(&1_u32.to_le_bytes());
    }
    let (done, files) = unpacked(&lies, &limits());
    assert!(done.is_err());
    assert!(files.iter().all(|f| f.1.len() <= 1 << 20));
    // Together, not each.
    let half = vec![0; 600 << 10];
    let bytes = zip(&[("a", &half), ("b", &half)]);
    assert!(matches!(
        unpacked(&bytes, &limits()).0,
        Err(Error::ZipTooLarge(_))
    ));
    // Many files.
    let names: Vec<String> = (0..101).map(|i| i.to_string()).collect();
    let many: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b"x"[..])).collect();
    assert!(matches!(
        unpacked(&zip(&many), &limits()).0,
        Err(Error::ZipFiles)
    ));
    assert_eq!(unpacked(&zip(&many[1..]), &limits()).0.unwrap().files, 100);
}

#[test]
fn damaged_zip_files() {
    let good = zip(&[("a", b"hello, hello, hello, hello"), ("b", b"second")]);
    for n in 0..good.len() {
        assert!(unpacked(&good[..n], &limits()).0.is_err());
        let mut bytes = good.clone();
        bytes[n] ^= 0x41;
        // Ends, and what comes out of it is whole.
        let _ = unpacked(&bytes, &limits());
    }
    assert!(matches!(
        unpacked(&zip(&[]), &limits()).0,
        Err(Error::Empty)
    ));
    assert!(!is_zip(&mut io::Cursor::new(b"PK")).unwrap());
}

#[test]
fn a_full_drive() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.zip");
    std::fs::write(&path, zip(&[("a", b"x")])).unwrap();
    let no = AtomicBool::new(false);
    let folder = dir.path().join("f");
    std::fs::create_dir(&folder).unwrap();
    let file = File::open(&path).unwrap();
    let done = unpack(file, &folder, &limits(), &|| Ok(2 << 10), &no, &|_| {});
    assert!(matches!(done, Err(Error::DiskFull)));
}
