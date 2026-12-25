//! Too much, too long, too slow.

use super::*;

#[test]
fn large_requests_are_refused() {
    let house = House::new();
    let long = "x".repeat(10_000);
    let reply = post(house.port, "/api/login", "", &log_in_body("all", &long));
    assert_eq!(reply.status, 413);
    // The length is a lie: nothing waits for the rest.
    let request = format!(
        "POST /api/login HTTP/1.1\r\nHost: 127.0.0.1:{0}\r\nOrigin: http://127.0.0.1:{0}\r\n\
         Connection: close\r\nContent-Type: application/json\r\nContent-Length: 99999999999\r\n\r\n",
        house.port
    );
    assert_eq!(raw(house.port, &request).unwrap().status, 413);
    // In pieces, without a length.
    let request = format!(
        "POST /api/login HTTP/1.1\r\nHost: 127.0.0.1:{0}\r\nOrigin: http://127.0.0.1:{0}\r\n\
         Connection: close\r\nContent-Type: application/json\r\n\
         Transfer-Encoding: chunked\r\n\r\n2000\r\n{1}\r\n0\r\n\r\n",
        house.port,
        "y".repeat(0x2000)
    );
    assert_eq!(raw(house.port, &request).unwrap().status, 413);

    let target = format!("/{}", "a".repeat(5000));
    assert_eq!(get(house.port, &target, "").status, 414);
    let header = format!("X-Long: {}\r\n", "b".repeat(100_000));
    let request = format!(
        "GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{header}\r\n",
        house.port
    );
    assert!(raw(house.port, &request).is_none_or(|r| r.status == 431));
    let many = "X-Many: 1\r\n".repeat(200);
    let request = format!(
        "GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n{many}\r\n",
        house.port
    );
    assert!(raw(house.port, &request).is_none_or(|r| r.status == 431));
    // Two lengths could make two servers read two different requests.
    let request = format!(
        "POST /api/login HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: 5\r\n\
         Content-Length: 50\r\n\r\nhello",
        house.port
    );
    assert!(raw(house.port, &request).is_none_or(|r| r.status == 400));
}

#[test]
fn slow_ones_lose_their_connection() {
    let house = House::new();
    let start = Instant::now();
    let mut slow = connect(house.port);
    slow.write_all(b"GET / HTTP/1.1\r\nHost: 127").unwrap();
    let mut out = Vec::new();
    let _ = slow.read_to_end(&mut out);
    assert!(start.elapsed() < Duration::from_secs(10));
    // An open one without a next request, too.
    let start = Instant::now();
    let mut idle = connect(house.port);
    write!(
        idle,
        "GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
        house.port
    )
    .unwrap();
    let _ = idle.read_to_end(&mut out);
    assert!(start.elapsed() < Duration::from_secs(10));
}

#[test]
fn one_computer_cannot_take_all_connections() {
    let house = House::new();
    let held: Vec<TcpStream> = (0..16).map(|_| connect(house.port)).collect();
    // The next one is closed at once.
    let mut one_more = connect(house.port);
    let mut out = Vec::new();
    let start = Instant::now();
    let _ = one_more.read_to_end(&mut out);
    assert!(out.is_empty() && start.elapsed() < Duration::from_millis(800));
    drop(held);
    wait_for("a free place", || {
        let request = format!(
            "GET / HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
            house.port
        );
        raw(house.port, &request).is_some_and(|r| r.status == 200)
    });
}

#[test]
fn off_is_off() {
    let mut house = House::new();
    let port = house.port;
    let browser = house.log_in("all");
    let mut open = connect(port);
    let off = WebSettings {
        enabled: false,
        port,
        ..WebSettings::default()
    };
    house.server.set_settings(&off).unwrap();
    wait_for("the end", || house.server.state() == WebState::Off);
    wait_for("a closed port", || {
        TcpStream::connect(("127.0.0.1", port)).is_err()
    });
    let mut out = Vec::new();
    let _ = open.read_to_end(&mut out);
    assert!(out.is_empty());
    // On again: old sessions are not valid any more.
    house.start(|_| {});
    assert_eq!(browser.get("/api/studies").status, 401);
    assert!(house.server.shutdown());
}

#[test]
fn it_does_not_start_without_an_account_or_open_to_others_without_tls() {
    let dir = tempfile::tempdir().unwrap();
    let library = Library::open(dir.path()).unwrap();
    let server = WebServer::open(library).unwrap();
    assert_eq!(server.state(), WebState::Off);
    assert!(server.accounts().unwrap().is_empty());
    let on = WebSettings {
        enabled: true,
        port: free_port(),
        ..WebSettings::default()
    };
    assert!(server.set_settings(&on).is_err());
    let config = AccountConfig {
        name: "a".into(),
        ..AccountConfig::default()
    };
    assert!(server.add_account(&config, "short").is_err());
    let id = server.add_account(&config, PASSWORD).unwrap();
    let mut others = on.clone();
    others.others = true;
    assert!(server.set_settings(&others).is_err());
    others.tls = Some(WebTls {
        certificate: dir.path().join("none"),
        key: dir.path().join("none"),
    });
    assert!(server.set_settings(&others).is_err());
    server.set_settings(&on).unwrap();
    assert!(server.remove_account(id).is_err());
    wait_for("the server", || {
        matches!(
            server.state(),
            WebState::Running { address, others: false, fingerprint: None }
                if address.ip().is_loopback()
        )
    });
}

/// Whatever somebody writes into the file, other computers do not get in without TLS.
#[test]
fn a_changed_file_does_not_open_the_door() {
    let house = House::new();
    let root = house.library.root().to_owned();
    let port = free_port();
    let text = format!(r#"{{"enabled":true,"port":{port},"others":true,"tls":null}}"#);
    let House {
        server,
        library,
        _dir,
        ..
    } = house;
    assert!(server.shutdown());
    let db = rusqlite::Connection::open(root.join("web/web.sqlite")).unwrap();
    db.execute("UPDATE setting SET value = ?1", [text]).unwrap();
    drop(db);
    let server = WebServer::open(library).unwrap();
    wait_for("the answer", || {
        matches!(server.state(), WebState::Failed(_))
    });
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
}

/// 32 MiB that are sent as they are.
fn large(house: &House) -> String {
    const SIDE: u16 = 4096;
    let mut object = slice(4, 1, 1);
    for tag in [tags::ROWS, tags::COLUMNS] {
        object.put(DataElement::new(tag, VR::US, PrimitiveValue::from(SIDE)));
    }
    let pixels: Vec<u16> = (0..usize::from(SIDE).pow(2)).map(|v| v as u16).collect();
    let pixels = PrimitiveValue::U16(pixels.into());
    object.put(DataElement::new(tags::PIXEL_DATA, VR::OW, pixels));
    house.import(&[file(object, uids::EXPLICIT_VR_LITTLE_ENDIAN)]);
    format!("/dicom-web/studies/{}", study_uid(4))
}

fn ask(house: &House, name: &str, target: &str) -> TcpStream {
    let mut stream = connect(house.port);
    let request = format!(
        "GET {target} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n{}\r\n",
        house.port,
        basic(name, PASSWORD)
    );
    stream.write_all(request.as_bytes()).unwrap();
    stream
}

#[test]
fn taking_an_answer_very_slowly_ends_it() {
    let house = House::new();
    let target = large(&house);
    let start = Instant::now();
    // It always gets on, with far less than the least that is asked for.
    let mut stream = ask(&house, "all", &target);
    let (mut all, mut part) = (0, vec![0; 32 << 10]);
    while let Ok(n) = stream.read(&mut part) {
        if n == 0 {
            break;
        }
        all += n;
        std::thread::sleep(Duration::from_millis(100));
        assert!(start.elapsed() < Duration::from_secs(60));
    }
    assert!(all < 32 << 20, "{all}");
    // At a usual pace it comes as a whole.
    let reply = house.dicomweb("all", &target, "");
    assert!(reply.status == 200 && reply.body.len() > 32 << 20);
}

#[test]
fn one_account_does_not_take_the_place_of_the_others() {
    let house = House::new();
    house.account("other", None, true);
    let target = large(&house);
    let held: Vec<TcpStream> = (0..8).map(|_| ask(&house, "all", &target)).collect();
    std::thread::sleep(Duration::from_millis(300));
    let start = Instant::now();
    let small = format!("/dicom-web/studies/{}", study_uid(1));
    assert_eq!(house.dicomweb("other", &small, "").status, 200);
    // Before the first of those has lost its connection.
    assert!(
        start.elapsed() < Duration::from_millis(1600),
        "{:?}",
        start.elapsed()
    );
    drop(held);
}
