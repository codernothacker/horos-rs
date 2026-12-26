//! Another database while the web server has work: accounts, shares and files that are on their
//! way belong to the one that they were made for. And none of it is in a file with settings.

use super::tests::settled;
use super::*;
use crate::browser::Request as Wish;
use crate::settings::file;
use crate::testing::*;
use egui_kittest::kittest::Queryable;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use viewer_library::{ImportOptions, StudyQuery};
use viewer_pacs::{AutoConfig, NodeConfig, PacsService, SavedSearch, StudySearch};
use viewer_web::AccountConfig;

const FIRST: &str = "seven quiet lamps";
const SECOND: &str = "eight other lamps";

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

/// Sends this, and gives the rest of the connection.
fn begin(port: u16, line: &str, headers: &str, length: usize, body: &[u8]) -> TcpStream {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let limit = Some(Duration::from_secs(60));
    stream.set_read_timeout(limit).unwrap();
    let head = format!(
        "{line} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\n\
         Connection: close\r\nContent-Length: {length}\r\n{headers}\r\n"
    );
    stream.write_all(head.as_bytes()).unwrap();
    // Whoever is refused may not get to send it.
    let _ = stream.write_all(body);
    stream
}

/// The number, the cookie and the body of an answer. `None` when the connection ended before.
fn end(mut stream: TcpStream) -> Option<(u16, String, Value)> {
    let mut bytes = Vec::new();
    let _ = stream.read_to_end(&mut bytes);
    let text = String::from_utf8_lossy(&bytes);
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status = head.split(' ').nth(1)?.parse().ok()?;
    let mut lines = head.lines();
    let cookie = lines.find_map(|l| {
        let (name, value) = l.split_once(": ")?;
        let first = value.split(';').next()?;
        name.eq_ignore_ascii_case("set-cookie")
            .then(|| first.to_owned())
    });
    let body = body.find('{').map_or("", |at| &body[at..]);
    let body = body.rfind('}').map_or("", |at| &body[..=at]);
    Some((
        status,
        cookie.unwrap_or_default(),
        serde_json::from_str(body).unwrap_or_default(),
    ))
}

/// The headers of somebody who is logged in.
fn log_in(port: u16, name: &str, password: &str) -> Result<String, u16> {
    let body = serde_json::json!({ "name": name, "password": password }).to_string();
    let kind = "Content-Type: application/json\r\n";
    let stream = begin(port, "POST /api/login", kind, body.len(), body.as_bytes());
    match end(stream).expect("an answer") {
        (200, cookie, said) => Ok(format!(
            "Cookie: {cookie}\r\nX-Viewer-Proof: {}\r\nSec-Fetch-Site: same-origin\r\n",
            said["proof"].as_str().unwrap()
        )),
        (status, ..) => Err(status),
    }
}

/// The patients of the studies that somebody sees.
fn seen(port: u16, who: &str) -> Result<Vec<String>, u16> {
    let answer = end(begin(port, "GET /api/studies", who, 0, &[])).expect("an answer");
    match answer {
        (200, _, said) => {
            let rows = said["studies"].as_array().unwrap().iter();
            Ok(rows
                .map(|r| r["patient_id"].as_str().unwrap().into())
                .collect())
        }
        (status, ..) => Err(status),
    }
}

/// `sent` bytes of a file.
fn upload(port: u16, who: &str, bytes: &[u8], sent: usize) -> TcpStream {
    let headers = format!("Content-Type: application/dicom\r\n{who}");
    let line = "POST /api/upload";
    begin(port, line, &headers, bytes.len(), &bytes[..sent])
}

fn patients(library: &Library) -> Vec<String> {
    let rows = library.studies(&StudyQuery::default()).unwrap().rows;
    let mut all: Vec<String> = rows.into_iter().map(|r| r.patient_id).collect();
    all.sort();
    all
}

/// Files of uploads that are not in the library.
fn waiting(library: &Path) -> usize {
    let mut open = vec![library.to_owned()];
    let mut found = 0;
    while let Some(folder) = open.pop() {
        for entry in folder.read_dir().into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                open.push(path);
            } else if path.parent().is_some_and(|p| p.ends_with(".upload")) {
                found += 1;
            }
        }
    }
    found
}

/// With "guest", who sees no study by himself, and "bringer", who may send files.
fn switch_on(root: &Path, web: u16, dicom: u16, names: &[&str], password: &str) {
    let library = Library::open(root).unwrap();
    let server = WebServer::open(library.clone()).unwrap();
    for name in names {
        let account = AccountConfig {
            name: (*name).into(),
            albums: Some(vec![]),
            upload: *name == "bringer",
            ..AccountConfig::default()
        };
        server.add_account(&account, password).unwrap();
    }
    let mut settings = server.settings();
    (settings.enabled, settings.port) = (true, web);
    server.set_settings(&settings).unwrap();
    server.shutdown();
    let service = PacsService::open(library).unwrap();
    let mut settings = service.settings();
    (settings.listener.enabled, settings.listener.port) = (dicom != 0, dicom);
    if dicom != 0 {
        service.set_settings(&settings).unwrap();
    }
    service.shutdown();
}

fn answers(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).is_ok()
}

fn ask_for(p: &mut Program, folder: &Path) {
    app(p).browser_request(Wish::Databases(Some(folder.into())));
    until(p, "an answer", |a| a.databases.is_settled());
    p.run_steps(3);
    assert_eq!(app(p).databases.trouble(), None);
    p.get_by_label_contains("The web server");
}

fn go(p: &mut Program, folder: &Path) {
    p.get_by_label("Open it").click();
    p.run_steps(2);
    let wanted = folder.canonicalize().unwrap();
    until(p, "the other database", |a| {
        a.library_open() && a.folder().canonicalize().unwrap() == wanted
    });
}

fn serves(p: &mut Program, port: u16) {
    until(p, "the web server", |a| settled(a) && answers(port));
}

#[test]
fn accounts_shares_and_uploads_stay_with_their_database() {
    let folder = tempfile::tempdir().unwrap();
    let first = folder.path().join("library");
    let second = folder.path().join("Second");
    // Both on the same port, and with an account of the same name and number.
    let (web, dicom) = (free_port(), free_port());
    switch_on(&first, web, dicom, &["guest", "bringer"], FIRST);
    switch_on(&second, web, 0, &["guest"], SECOND);
    let files = make_test_data::pacs::archive();
    let of = |name: &str| &files.iter().find(|f| f.0.starts_with(name)).unwrap().1;
    let (half, whole, own) = (of("2010-1"), of("2011-1"), of("2012-1"));
    let there = Library::open(&second).unwrap();
    std::fs::write(folder.path().join("own.dcm"), own).unwrap();
    let import = there.import(
        vec![folder.path().join("own.dcm")],
        ImportOptions::default(),
    );
    import.unwrap().wait().unwrap();
    let of_second = patients(&there);
    assert_eq!(of_second.len(), 1);
    drop(there);

    let mut p = with_studies(folder.path());
    serves(&mut p, web);
    assert!(answers(dicom));
    let here = app(&mut p).library().unwrap().clone();
    // The study of the second one has this number as well.
    let shared = here.studies(&StudyQuery::default()).unwrap().rows;
    let shared = shared.into_iter().min_by_key(|r| r.id).unwrap();
    let before = patients(&here);
    drop(here);
    let study = shared.id;
    let link = &app(&mut p).features.web.desk.as_ref().unwrap().link;
    link.ask(move |server, _| {
        let accounts = server.accounts().unwrap();
        let guest = accounts.iter().find(|a| a.name == "guest").unwrap();
        server.share(guest.id, &[study], None).unwrap();
    });
    let guest = log_in(web, "guest", FIRST).unwrap();
    until(&mut p, "the share", |_| {
        seen(web, &guest).unwrap() == [shared.patient_id.clone()]
    });
    let bringer = log_in(web, "bringer", FIRST).unwrap();

    // Half a file is there, and a whole one comes while the database ends.
    let mut upload_begun = upload(web, &bringer, half, half.len() / 2);
    until(&mut p, "the half file", |_| waiting(&first) == 1);
    ask_for(&mut p, &second);
    let upload_whole = upload(web, &bringer, whole, whole.len());
    go(&mut p, &second);
    let _ = upload_begun.write_all(&half[half.len() / 2..]);
    let ended = end(upload_begun);
    assert!(ended.as_ref().is_none_or(|a| a.0 != 200), "{ended:?}");
    // Whoever was told that it is stored finds it later. Without an answer it can be there too.
    let stored = end(upload_whole).is_some_and(|a| a.0 == 200);

    serves(&mut p, web);
    assert!(!answers(dicom));
    for who in [&guest, &bringer] {
        assert_eq!(seen(web, who), Err(401));
        let refused = end(upload(web, who, whole, whole.len()));
        assert!(refused.is_none_or(|a| a.0 == 401));
    }
    for name in ["guest", "bringer"] {
        assert_eq!(log_in(web, name, FIRST), Err(401));
    }
    // Neither the share nor the number of its study means anything here.
    let other = log_in(web, "guest", SECOND).unwrap();
    assert_eq!(seen(web, &other), Ok(vec![]));
    let news = |p: &mut Program| {
        let page = &app(p).features.web.desk.as_ref().unwrap().page;
        let accounts = page.news.as_ref().unwrap().accounts.iter();
        let mut all: Vec<_> = accounts.map(|a| (a.name.clone(), a.shared.len())).collect();
        all.sort();
        all
    };
    assert_eq!(news(&mut p), [("guest".to_owned(), 0)]);
    let there = app(&mut p).library().unwrap().clone();
    assert_eq!((patients(&there), waiting(&second)), (of_second.clone(), 0));
    drop(there);

    ask_for(&mut p, &first);
    go(&mut p, &first);
    serves(&mut p, web);
    assert_eq!(
        news(&mut p),
        [("bringer".to_owned(), 0), ("guest".to_owned(), 1)]
    );
    for who in [&guest, &bringer, &other] {
        assert_eq!(seen(web, who), Err(401));
    }
    assert_eq!(log_in(web, "guest", SECOND), Err(401));
    let guest = log_in(web, "guest", FIRST).unwrap();
    assert_eq!(seen(web, &guest), Ok(vec![shared.patient_id.clone()]));
    assert_eq!(waiting(&first), 0);
    let here = app(&mut p).library().unwrap().clone();
    let more = patients(&here).len() - before.len();
    assert!(more <= 1 && (more == 1 || !stored), "{more} {stored}");
    // Both can be sent again.
    let bringer = log_in(web, "bringer", FIRST).unwrap();
    for bytes in [half, whole] {
        let answer = end(upload(web, &bringer, bytes, bytes.len())).unwrap();
        assert_eq!(answer.0, 200, "{:?}", answer.2);
    }
    assert_eq!(patients(&here).len(), before.len() + 2);
    drop(here);
    let there = Library::open_within(&second, Duration::from_secs(20)).unwrap();
    assert_eq!(patients(&there), of_second);
}

/// Everything that a user can enter for the network, with a mark, in a database that is open.
#[test]
fn a_file_with_settings_has_nothing_of_the_network() {
    let folder = tempfile::tempdir().unwrap();
    let library = Library::open(folder.path().join("library")).unwrap();
    let service = PacsService::open(library).unwrap();
    let node = NodeConfig::new("marknode", "mark.example", 11_113, "MARKTITLE");
    let node = service.add_node(&node).unwrap();
    let search = StudySearch {
        patient_name: "Markpatient".into(),
        ..StudySearch::default()
    };
    let saved = SavedSearch {
        name: "marksearch".into(),
        search: search.clone(),
        days: None,
        until: None,
        nodes: Some(vec![node]),
    };
    service.save_search(&saved).unwrap();
    let auto = AutoConfig {
        name: "markauto".into(),
        nodes: vec![node],
        search,
        ..AutoConfig::default()
    };
    service.add_auto(&auto).unwrap();
    assert_eq!(service.saved_searches().unwrap().len(), 1);
    service.shutdown();
    let mut p = with_studies(folder.path());
    let library = app(&mut p).library().unwrap().clone();
    let study = library.studies(&StudyQuery::default()).unwrap().rows[0].clone();
    app(&mut p).request(Request::Show(FeatureTab(Kind::Web, TAB)));
    until(&mut p, "web server", settled);
    let port = free_port();
    let link = &app(&mut p).features.web.desk.as_ref().unwrap().link;
    link.ask(move |server, _| {
        let account = AccountConfig {
            name: "markaccount".into(),
            albums: Some(vec![]),
            upload: true,
            until: Some(4_102_444_801),
            ..AccountConfig::default()
        };
        let id = server.add_account(&account, FIRST).unwrap();
        server.share(id, &[study.id], Some(4_070_908_801)).unwrap();
        let mut settings = server.settings();
        (settings.enabled, settings.port) = (true, port);
        settings.shown_as = "markserver".into();
        server.set_settings(&settings).unwrap();
    });
    until(&mut p, "the account", |a| {
        let page = &a.features.web.desk.as_ref().unwrap().page;
        settled(a) && page.news.as_ref().unwrap().accounts.len() == 1 && answers(port)
    });
    app(&mut p).settings_mut().pacs.nodes_left_out = vec![node.0];
    app(&mut p).settings_mut().pacs.on_demand = vec![node.0];
    p.run_steps(3);

    let settings = app(&mut p).settings_mut().clone();
    let text = String::from_utf8(file::write(&settings).unwrap()).unwrap();
    let words = text.to_lowercase();
    let port = port.to_string();
    for word in [
        "mark",
        "lamps",
        "11113",
        "4102444801",
        "4070908801",
        port.as_str(),
        study.patient_id.to_lowercase().as_str(),
        "account",
        "upload",
        "share",
        "node",
        "on_demand",
        "search",
    ] {
        assert!(!words.contains(word), "{word}");
    }

    // Nor does a file bring any of it.
    let mut all: Value = serde_json::from_str(&text).unwrap();
    let foreign = serde_json::json!({
        "accounts": [{ "name": "stranger", "upload": true }],
        "nodes_left_out": [7], "on_demand": [7], "enabled": true, "others": true,
    });
    for part in ["web", "pacs", "accounts"] {
        all["settings"][part] = foreign.clone();
    }
    let read = file::read(all.to_string().as_bytes(), &settings).unwrap();
    assert_eq!(read.settings, settings);
}
