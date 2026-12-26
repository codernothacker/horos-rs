//! The whole server over real connections, with a client that can also send what no browser
//! would. Loopback only.

mod attack;
mod files;
mod limits;
mod pages;
mod persons;
mod sharing;
mod tls;
mod upload;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_object::InMemDicomObject;
use dicom_object::meta::FileMetaTableBuilder;
use serde_json::Value;
use viewer_library::{AlbumId, ImportOptions, Library, StudyId, StudyQuery};

use crate::*;

const PASSWORD: &str = "quiet river 42 stones";
/// A name that would run as a program if it were put into a page as HTML.
const EVIL: &str = "<script>alert(1)</script>^\"'&";

fn study_uid(study: u32) -> String {
    format!("1.2.826.0.1.3680043.10.999.{study}")
}

fn slice(study: u32, series: u32, image: u32) -> InMemDicomObject {
    let us = |tag: Tag, v: u16| DataElement::new(tag, VR::US, PrimitiveValue::from(v));
    let pixels: Vec<u16> = (0..64).map(|v| (v * 7 + image) as u16).collect();
    let text = |tag, vr, text: String| DataElement::new(tag, vr, text);
    let series_uid = format!("{}.{series}", study_uid(study));
    InMemDicomObject::from_element_iter([
        text(
            tags::SOP_CLASS_UID,
            VR::UI,
            uids::CT_IMAGE_STORAGE.to_owned(),
        ),
        text(
            tags::SOP_INSTANCE_UID,
            VR::UI,
            format!("{series_uid}.{image}"),
        ),
        text(tags::STUDY_DATE, VR::DA, format!("2024011{study}")),
        text(tags::MODALITY, VR::CS, "CT".into()),
        text(tags::STUDY_DESCRIPTION, VR::LO, format!("Thorax {study}")),
        text(
            tags::PATIENT_NAME,
            VR::PN,
            match study {
                1 => EVIL.to_owned(),
                n => format!("Test^Patient{n}"),
            },
        ),
        text(tags::PATIENT_ID, VR::LO, format!("ID{study}")),
        text(tags::STUDY_INSTANCE_UID, VR::UI, study_uid(study)),
        text(tags::SERIES_INSTANCE_UID, VR::UI, series_uid),
        text(tags::SERIES_NUMBER, VR::IS, series.to_string()),
        text(tags::INSTANCE_NUMBER, VR::IS, image.to_string()),
        text(
            tags::IMAGE_POSITION_PATIENT,
            VR::DS,
            format!("0\\0\\{image}"),
        ),
        text(
            tags::IMAGE_ORIENTATION_PATIENT,
            VR::DS,
            "1\\0\\0\\0\\1\\0".into(),
        ),
        text(tags::PIXEL_SPACING, VR::DS, "1\\1".into()),
        text(tags::RESCALE_INTERCEPT, VR::DS, "-1024".into()),
        text(tags::RESCALE_SLOPE, VR::DS, "1".into()),
        text(
            tags::PHOTOMETRIC_INTERPRETATION,
            VR::CS,
            "MONOCHROME2".into(),
        ),
        us(tags::SAMPLES_PER_PIXEL, 1),
        us(tags::ROWS, 8),
        us(tags::COLUMNS, 8),
        us(tags::BITS_ALLOCATED, 16),
        us(tags::BITS_STORED, 16),
        us(tags::HIGH_BIT, 15),
        us(tags::PIXEL_REPRESENTATION, 0),
        DataElement::new(tags::PIXEL_DATA, VR::OW, PrimitiveValue::U16(pixels.into())),
    ])
}

fn file(object: InMemDicomObject, syntax: &str) -> Vec<u8> {
    let meta = FileMetaTableBuilder::new().transfer_syntax(syntax);
    let mut out = Vec::new();
    object.with_meta(meta).unwrap().write_all(&mut out).unwrap();
    out
}

struct House {
    server: WebServer,
    library: Library,
    port: u16,
    _dir: tempfile::TempDir,
}

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Reply {
    fn read(bytes: &[u8]) -> Option<Self> {
        let end = bytes.windows(4).position(|w| w == b"\r\n\r\n")?;
        let head = String::from_utf8_lossy(&bytes[..end]).into_owned();
        let mut lines = head.split("\r\n");
        let status = lines.next()?.split(' ').nth(1)?.parse().ok()?;
        let headers: Vec<(String, String)> = lines
            .filter_map(|l| l.split_once(": "))
            .map(|(n, v)| (n.to_ascii_lowercase(), v.to_owned()))
            .collect();
        let mut out = Self {
            status,
            headers,
            body: bytes[end + 4..].to_vec(),
        };
        if out.header("transfer-encoding") == Some("chunked") {
            out.body = dechunk(&out.body)?;
        }
        Some(out)
    }

    fn header(&self, name: &str) -> Option<&str> {
        let mut all = self.headers.iter().filter(|(n, _)| n == name);
        all.next().map(|(_, v)| v.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// `None` when the end is missing.
fn dechunk(mut bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line = bytes.windows(2).position(|w| w == b"\r\n")?;
        let length = std::str::from_utf8(&bytes[..line]).ok()?;
        let length = usize::from_str_radix(length, 16).ok()?;
        bytes = &bytes[line + 2..];
        if length == 0 {
            return Some(out);
        }
        out.extend(bytes.get(..length)?);
        bytes = bytes.get(length + 2..)?;
    }
}

/// Who is logged in with the pages.
#[derive(Clone)]
struct Browser {
    port: u16,
    cookie: String,
    proof: String,
}

impl Browser {
    fn headers(&self) -> String {
        format!(
            "Cookie: viewer={}\r\nX-Viewer-Proof: {}\r\nSec-Fetch-Site: same-origin\r\n",
            self.cookie, self.proof
        )
    }

    fn get(&self, target: &str) -> Reply {
        get(self.port, target, &self.headers())
    }

    fn post(&self, target: &str, body: &str) -> Reply {
        post(self.port, target, &self.headers(), body)
    }
}

fn connect(port: u16) -> TcpStream {
    let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    stream
}

/// Sends these bytes, and reads until the connection ends.
fn raw(port: u16, request: &str) -> Option<Reply> {
    let mut stream = connect(port);
    let _ = stream.write_all(request.as_bytes());
    let mut out = Vec::new();
    let _ = stream.read_to_end(&mut out);
    Reply::read(&out)
}

fn get(port: u16, target: &str, headers: &str) -> Reply {
    let request = format!(
        "GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n{headers}\r\n"
    );
    raw(port, &request).expect("an answer")
}

fn post(port: u16, target: &str, headers: &str, body: &str) -> Reply {
    let request = format!(
        "POST {target} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\
         Origin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n{headers}\r\n{body}",
        body.len()
    );
    raw(port, &request).expect("an answer")
}

fn log_in_body(name: &str, password: &str) -> String {
    serde_json::json!({ "name": name, "password": password }).to_string()
}

fn wait_for(what: &str, condition: impl Fn() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < Duration::from_secs(20), "no {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

impl House {
    /// Studies 1 to 3 with two images each, the third in Implicit VR; "all" sees everything,
    /// "ward" only the album with study 2, and may not take files.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::open(dir.path().join("library")).unwrap();
        let mut paths: Vec<PathBuf> = Vec::new();
        for (study, image) in (1..=3).flat_map(|s| [(s, 1), (s, 2)]) {
            let path = dir.path().join(format!("{study}-{image}"));
            let syntax = match study {
                3 => uids::IMPLICIT_VR_LITTLE_ENDIAN,
                _ => uids::EXPLICIT_VR_LITTLE_ENDIAN,
            };
            slice(study, 1, image)
                .with_meta(FileMetaTableBuilder::new().transfer_syntax(syntax))
                .unwrap()
                .write_to_file(&path)
                .unwrap();
            paths.push(path);
        }
        let job = library.import(paths, ImportOptions::default()).unwrap();
        assert_eq!(job.wait().unwrap().failed, 0);
        let server = WebServer::open(library.clone()).unwrap();
        let mut house = Self {
            server,
            library,
            port: free_port(),
            _dir: dir,
        };
        let album = house.library.create_album("Ward").unwrap();
        house.library.add_to_album(album, &[house.id(2)]).unwrap();
        house.account("all", None, true);
        house.account("ward", Some(vec![album]), false);
        house.start(|_| {});
        house
    }

    /// Puts files into the library, and gives their study.
    fn import(&self, files: &[Vec<u8>]) -> StudyId {
        let dir = tempfile::tempdir().unwrap();
        let one = |(i, bytes): (usize, &Vec<u8>)| {
            let path = dir.path().join(i.to_string());
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let paths = files.iter().enumerate().map(one).collect();
        let job = self.library.import(paths, ImportOptions::default());
        let summary = job.unwrap().wait().unwrap();
        assert_eq!(summary.failed, 0);
        summary.studies[0]
    }

    fn account(&self, name: &str, albums: Option<Vec<AlbumId>>, files: bool) -> AccountId {
        let config = AccountConfig {
            name: name.into(),
            albums,
            files,
            ..AccountConfig::default()
        };
        self.server.add_account(&config, PASSWORD).unwrap()
    }

    fn start(&mut self, change: impl FnOnce(&mut WebSettings)) {
        let mut settings = WebSettings {
            enabled: true,
            port: self.port,
            ..WebSettings::default()
        };
        change(&mut settings);
        self.port = settings.port;
        self.server.set_settings(&settings).unwrap();
        wait_for("the server", || {
            matches!(self.server.state(), WebState::Running { address, .. }
                if address.port() == self.port)
        });
    }

    /// Of the library.
    fn id(&self, study: u32) -> StudyId {
        let rows = self.library.studies(&StudyQuery::default()).unwrap().rows;
        let uid = Some(study_uid(study));
        rows.iter()
            .find(|r| r.study_instance_uid == uid)
            .unwrap()
            .id
    }

    fn series(&self, study: u32) -> i64 {
        self.library.series(self.id(study)).unwrap()[0].id.0
    }

    fn log_in(&self, name: &str) -> Browser {
        let reply = post(self.port, "/api/login", "", &log_in_body(name, PASSWORD));
        assert_eq!(reply.status, 200, "{}", reply.text());
        let cookie = reply.header("set-cookie").unwrap();
        let cookie = cookie.split([';', '=']).nth(1).unwrap().to_owned();
        Browser {
            port: self.port,
            cookie,
            proof: reply.json()["proof"].as_str().unwrap().to_owned(),
        }
    }

    /// As another program does.
    fn dicomweb(&self, name: &str, target: &str, headers: &str) -> Reply {
        let secret = basic(name, PASSWORD);
        get(self.port, target, &format!("{secret}{headers}"))
    }
}

fn basic(name: &str, password: &str) -> String {
    use base64::Engine;
    let code = base64::prelude::BASE64_STANDARD.encode(format!("{name}:{password}"));
    format!("Authorization: Basic {code}\r\n")
}
