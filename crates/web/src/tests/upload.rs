//! Files that accounts bring, studies that are shared with one, and accounts that end.

use super::*;

/// As the page does it.
fn send(browser: &Browser, bytes: &[u8]) -> Reply {
    let port = browser.port;
    let headers = format!(
        "Origin: http://127.0.0.1:{port}\r\nContent-Type: application/dicom\r\n{}",
        browser.headers()
    );
    send_with(port, &headers, bytes.len(), bytes)
}

fn send_with(port: u16, headers: &str, length: usize, bytes: &[u8]) -> Reply {
    let request = format!(
        "POST /api/upload HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\
         Content-Length: {length}\r\n{headers}\r\n"
    );
    let mut stream = connect(port);
    let mut all = request.into_bytes();
    all.extend(bytes);
    let _ = stream.write_all(&all);
    let mut out = Vec::new();
    let _ = stream.read_to_end(&mut out);
    Reply::read(&out).expect("an answer")
}

fn image(study: u32, series: u32, image: u32) -> Vec<u8> {
    let object = slice(study, series, image);
    file(object, uids::EXPLICIT_VR_LITTLE_ENDIAN)
}

impl House {
    fn bringer(&self, name: &str, albums: Option<Vec<AlbumId>>) -> (AccountId, Browser) {
        let config = AccountConfig {
            name: name.into(),
            albums,
            upload: true,
            ..AccountConfig::default()
        };
        let id = self.server.add_account(&config, PASSWORD).unwrap();
        (id, self.log_in(name))
    }

    fn count(&self) -> usize {
        self.library
            .studies(&StudyQuery::default())
            .unwrap()
            .rows
            .len()
    }

    /// What waits to become part of the library.
    fn left(&self) -> usize {
        let folder = self.library.incoming_dir().join(".upload");
        folder.read_dir().map_or(0, Iterator::count)
    }
}

fn seen(browser: &Browser) -> Vec<i64> {
    let rows = browser.get("/api/studies").json()["studies"].clone();
    let rows = rows.as_array().unwrap().iter();
    rows.map(|r| r["id"].as_i64().unwrap()).collect()
}

#[test]
fn only_an_account_that_may_brings_a_file() {
    let house = House::new();
    let bytes = image(4, 1, 1);
    // Also not the one that sees everything.
    for name in ["all", "ward"] {
        let reply = send(&house.log_in(name), &bytes);
        assert_eq!(reply.status, 403, "{name}");
    }
    assert_eq!(house.count(), 3);
    let (_, guest) = house.bringer("guest", None);
    let port = house.port;
    let origin = format!("Origin: http://127.0.0.1:{port}\r\n");
    let kind = "Content-Type: application/dicom\r\n";
    let own = guest.headers();
    let status = |headers: &str| send_with(port, headers, bytes.len(), &bytes).status;
    // From another site, as a form, without the second secret, and with a password only.
    let foreign = format!("Origin: http://evil.example\r\n{kind}{own}");
    assert_eq!(status(&foreign), 403);
    assert_eq!(status(&format!("{kind}{own}")), 403);
    for other in ["application/json", "multipart/form-data", "text/plain"] {
        let form = format!("{origin}Content-Type: {other}\r\n{own}");
        assert_eq!(status(&form), 415, "{other}");
    }
    let half = format!("{origin}{kind}Cookie: viewer={}\r\n", guest.cookie);
    assert_eq!(status(&half), 401);
    let basic = format!("{origin}{kind}{}", basic("guest", PASSWORD));
    assert_eq!(status(&basic), 401);
    assert_eq!((house.count(), house.left()), (3, 0));

    let events = house.server.events();
    let reply = send(&guest, &bytes);
    assert_eq!(
        (reply.status, reply.text()),
        (200, r#"{"stored":"new"}"#.into())
    );
    assert_eq!(house.count(), 4);
    let stored = WebEvent::Stored(house.id(4));
    wait_for("the news", || events.try_iter().any(|e| e == stored));
    let files = house.library.study_files(house.id(4)).unwrap();
    assert_eq!(std::fs::read(&files[0].path).unwrap(), bytes);
    // Again, and with other content under the same number.
    assert_eq!(send(&guest, &bytes).json()["stored"], "known");
    let mut changed = slice(4, 1, 1);
    changed.put(DataElement::new(tags::STUDY_DESCRIPTION, VR::LO, "Else"));
    let changed = file(changed, uids::EXPLICIT_VR_LITTLE_ENDIAN);
    assert_eq!(send(&guest, &changed).status, 409);
    assert!(house.library.conflicts().unwrap().is_empty());
    assert_eq!(std::fs::read(&files[0].path).unwrap(), bytes);
    assert_eq!((house.count(), house.left()), (4, 0));
    let study = Some(house.id(4));
    wait_for("the log", || {
        let log = house.server.access(20).unwrap();
        let brought = log.iter().find(|a| a.action == Action::Upload);
        let refused = log.iter().any(|a| a.action == Action::Refused);
        refused
            && brought.is_some_and(|b| {
                b.study == study && b.count == 2 && b.account.as_deref() == Some("guest")
            })
    });
}

#[test]
fn what_is_no_good_leaves_nothing() {
    let house = House::new();
    let (_, guest) = house.bringer("guest", None);
    let good = image(4, 1, 1);
    let mut nameless = slice(4, 1, 1);
    nameless.remove_element(tags::STUDY_INSTANCE_UID);
    let nameless = file(nameless, uids::EXPLICIT_VR_LITTLE_ENDIAN);
    let half = &good[..good.len() / 4];
    // An archive is not unpacked, whatever is in it.
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("../../1.dcm", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(&good).unwrap();
    let zip = zip.finish().unwrap().into_inner();
    for bad in [&b""[..], b"MZ\x90\0 a program", half, &nameless, &zip] {
        assert_eq!(send(&guest, bad).status, 422, "{}", bad.len());
    }
    assert!(house.library.quarantined().unwrap().is_empty());
    // Too long by what it says, and less than it says.
    let port = house.port;
    let headers = format!(
        "Origin: http://127.0.0.1:{port}\r\nContent-Type: application/dicom\r\n{}",
        guest.headers()
    );
    assert_eq!(send_with(port, &headers, 5 << 20, &good).status, 413);
    let start = Instant::now();
    assert_eq!(send_with(port, &headers, good.len() + 1, &good).status, 408);
    assert!(start.elapsed() < Duration::from_secs(15));
    // Without a length nobody can tell whether there is room.
    let chunked = format!(
        "POST /api/upload HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\
         Transfer-Encoding: chunked\r\n{headers}\r\n0\r\n\r\n"
    );
    assert_eq!(raw(port, &chunked).unwrap().status, 411);
    // The disk is as good as full.
    house.server.set_reserve(u64::MAX);
    assert_eq!(send(&guest, &good).status, 507);
    assert_eq!((house.count(), house.left()), (3, 0));
    house.server.set_reserve(0);
    assert_eq!(send(&guest, &good).status, 200);
}

/// Not even a file that is damaged or gone is put back from outside.
#[test]
fn nothing_that_is_here_is_replaced() {
    let house = House::new();
    let (_, guest) = house.bringer("guest", None);
    let bytes = image(4, 1, 1);
    assert_eq!(send(&guest, &bytes).status, 200);
    let path = house.library.study_files(house.id(4)).unwrap()[0]
        .path
        .clone();
    let mut damaged = bytes.clone();
    *damaged.last_mut().unwrap() ^= 1;
    for (now, answer) in [(Some(&damaged), 409), (Some(&vec![1]), 409), (None, 409)] {
        std::fs::remove_file(&path).unwrap();
        if let Some(now) = now {
            std::fs::write(&path, now).unwrap();
        }
        assert_eq!(send(&guest, &bytes).status, answer);
        assert_eq!(std::fs::read(&path).ok().as_ref(), now);
        std::fs::write(&path, &bytes).unwrap();
    }
    assert_eq!(send(&guest, &bytes).json()["stored"], "known");

    // Neither the patient nor the time of a study changes with what is brought for it.
    let before = house.library.study(house.id(4)).unwrap().unwrap();
    for (tag, vr, value) in [
        (tags::PATIENT_NAME, VR::PN, "Other^Name"),
        (tags::PATIENT_ID, VR::LO, "ID1"),
        (tags::STUDY_DATE, VR::DA, "19990101"),
    ] {
        let mut other = slice(4, 1, 2);
        other.put(DataElement::new(tag, vr, value));
        let other = file(other, uids::EXPLICIT_VR_LITTLE_ENDIAN);
        assert_eq!(send(&guest, &other).status, 409, "{value}");
    }
    let after = house.library.study(house.id(4)).unwrap().unwrap();
    assert_eq!((before, house.count(), house.left()), (after, 4, 0));
    assert!(house.library.conflicts().unwrap().is_empty());
}

/// The number of an object that belongs to another study here. The library keeps each number once
/// in a study, so this is a new object, and the other one is not touched.
#[test]
fn an_object_with_a_number_of_another_study() {
    let house = House::new();
    let (_, guest) = house.bringer("guest", Some(vec![]));
    let one = house.id(1);
    let state = || {
        let files = house.library.study_files(one).unwrap();
        let bytes = files.iter().map(|f| std::fs::read(&f.path).unwrap());
        let bytes: Vec<_> = bytes.collect();
        (house.library.study(one).unwrap(), files, bytes)
    };
    let before = state();
    let mut twin = slice(4, 1, 1);
    let number = format!("{}.1.1", study_uid(1));
    twin.put(DataElement::new(
        tags::SOP_INSTANCE_UID,
        VR::UI,
        number.clone(),
    ));
    let twin = file(twin, uids::EXPLICIT_VR_LITTLE_ENDIAN);
    // Again, it is known, and does not say anything about the other study.
    for answer in ["new", "known"] {
        assert_eq!(send(&guest, &twin).json()["stored"], answer);
    }
    assert_eq!(state(), before);
    assert_eq!((house.count(), house.left()), (4, 0));
    assert!(house.library.conflicts().unwrap().is_empty());
    let both = house.library.files_by_sop_instance_uid(&number).unwrap();
    let studies: Vec<_> = both.iter().map(|f| f.study).collect();
    assert_eq!(studies, [one, house.id(4)]);
    assert_eq!(std::fs::read(&both[1].path).unwrap(), twin);
}

#[test]
fn a_broken_connection_leaves_nothing() {
    let house = House::new();
    let (_, guest) = house.bringer("guest", None);
    let bytes = image(4, 1, 1);
    let port = house.port;
    let mut stream = connect(port);
    let head = format!(
        "POST /api/upload HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\n\
         Origin: http://127.0.0.1:{port}\r\nContent-Type: application/dicom\r\n{}\r\n",
        bytes.len(),
        guest.headers()
    );
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(&bytes[..500]).unwrap();
    wait_for("the beginning", || house.left() == 1);
    drop(stream);
    wait_for("the end", || house.left() == 0);
    assert_eq!(house.count(), 3);
}

/// Whoever may see little does not get more, and changes nothing for others, by bringing files.
/// Whoever breaks off after the last byte does not hide that the file was taken.
#[test]
fn a_file_is_in_the_log_also_when_nobody_waits_for_the_answer() {
    let house = House::new();
    let (_, browser) = house.bringer("bringer", None);
    let site = house.server.site.clone();
    let events = house.server.events();
    let all = site.uploads.available_permits();
    let bytes = image(9, 1, 1);
    let held = crate::store::lock(&site.storing);
    loop {
        let port = house.port;
        let request = format!(
            "POST /api/upload HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
             Origin: http://127.0.0.1:{port}\r\nContent-Type: application/dicom\r\n\
             Content-Length: {}\r\n{}\r\n",
            bytes.len(),
            browser.headers()
        );
        let mut stream = connect(port);
        stream.write_all(request.as_bytes()).unwrap();
        stream.write_all(&bytes).unwrap();
        let folder = house.library.incoming_dir().join(".upload");
        wait_for("the file", || {
            let files = folder.read_dir().into_iter().flatten().flatten();
            files.map(|f| f.metadata().map_or(0, |m| m.len())).max() == Some(bytes.len() as u64)
        });
        drop(stream);
        wait_for("the end", || site.uploads.available_permits() == all);
        // Otherwise the connection has ended before anybody looked at the file.
        if house.left() == 1 {
            break;
        }
    }
    drop(held);
    wait_for("the line", || {
        let log = house.server.access(100).unwrap();
        log.iter()
            .any(|l| l.action == Action::Upload && l.account.as_deref() == Some("bringer"))
    });
    assert_eq!((house.count(), house.left()), (4, 0));
    assert!(
        events
            .try_iter()
            .any(|e| e == WebEvent::Stored(house.id(9)))
    );
}

#[test]
fn what_was_brought_is_in_no_album_by_itself() {
    let house = House::new();
    let filter = viewer_library::StudyFilter {
        modalities: vec!["CT".into()],
        ..Default::default()
    };
    let every_ct = house.library.create_smart_album("CT", &filter).unwrap();
    let mine = house.library.create_album("Mine").unwrap();
    house.account("ct", Some(vec![every_ct]), true);
    let ct = house.log_in("ct");
    let (id, guest) = house.bringer("guest", Some(vec![mine, every_ct]));
    let old = seen(&ct);
    assert_eq!((old.len(), seen(&guest).len()), (3, 3));

    // The first file makes the study, and the second one is still taken.
    assert_eq!(send(&guest, &image(4, 1, 1)).status, 200);
    assert_eq!(send(&guest, &image(4, 1, 2)).status, 200);
    let new = house.id(4);
    assert_eq!(house.library.study_files(new).unwrap().len(), 2);
    assert_eq!((seen(&ct), seen(&guest)), (old.clone(), old.clone()));
    assert_eq!(guest.get(&format!("/api/studies/{}", new.0)).status, 404);
    // For the user's own list, and whoever may see everything, it is there.
    assert_eq!(seen(&house.log_in("all")).len(), 4);
    // The list goes on behind what was left out.
    let page = ct.get("/api/studies?offset=2").json();
    assert_eq!(page["studies"].as_array().unwrap().len(), 1);

    // Another account cannot add to it, nor to one that it does not see.
    let (_, stranger) = house.bringer("stranger", Some(vec![]));
    for study in [4, 1] {
        assert_eq!(send(&stranger, &image(study, 1, 9)).status, 403);
    }
    assert_eq!(house.library.study_files(house.id(1)).unwrap().len(), 2);
    assert_eq!(house.left(), 0);

    // Until the user says so.
    house.server.share(id, &[new], None).unwrap();
    assert!(seen(&guest).contains(&new.0) && !seen(&ct).contains(&new.0));
    house.library.add_to_album(mine, &[new]).unwrap();
    house.server.unshare(id, new).unwrap();
    assert!(seen(&guest).contains(&new.0));

    // What is gone can come back from elsewhere, and is then like all others.
    house.library.delete_studies(&[new]).unwrap();
    let House {
        server,
        library,
        _dir,
        port,
    } = house;
    assert!(server.shutdown());
    let house = House {
        server: WebServer::open(library.clone()).unwrap(),
        library,
        port,
        _dir,
    };
    wait_for("the server", || {
        matches!(house.server.state(), WebState::Running { .. })
    });
    house.import(&[image(4, 1, 1)]);
    assert_eq!(seen(&house.log_in("ct")).len(), 4);
}

#[test]
fn a_study_is_shared_with_one_account() {
    let house = House::new();
    let config = AccountConfig {
        name: "guest".into(),
        albums: Some(vec![]),
        files: true,
        ..AccountConfig::default()
    };
    let id = house.server.add_account(&config, PASSWORD).unwrap();
    let guest = house.log_in("guest");
    let (one, two) = (house.id(1), house.id(2));
    assert!(seen(&guest).is_empty());
    // One that is merged into another one is shared by itself.
    house.library.merge_studies(two, &[one]).unwrap();
    house.server.share(id, &[one], None).unwrap();
    // It is still logged in.
    assert_eq!(seen(&guest), [one.0]);
    let target = format!("/api/studies/{}", one.0);
    assert_eq!(guest.get(&target).status, 200);
    assert_eq!(guest.get(&format!("/api/studies/{}", two.0)).status, 404);
    let by_uid = |study| {
        let target = format!("/dicom-web/studies/{}/metadata", study_uid(study));
        house.dicomweb("guest", &target, "").status
    };
    assert_eq!((by_uid(1), by_uid(2)), (200, 404));
    assert!(guest.get("/api/studies?text=ID3").json()["studies"] == serde_json::json!([]));
    assert!(!seen(&house.log_in("ward")).contains(&one.0));
    house.server.unshare(id, one).unwrap();
    assert!(seen(&guest).is_empty());
    assert_eq!((guest.get(&target).status, by_uid(1)), (404, 404));
}

/// Neither what comes later, nor what is merged into it, nor a new study with the same number.
#[test]
fn a_share_is_what_was_chosen() {
    let house = House::new();
    let id = house.account("guest", Some(vec![]), true);
    let guest = house.log_in("guest");
    let one = house.id(1);
    house.server.share(id, &[one], None).unwrap();
    assert_eq!(house.server.accounts().unwrap().len(), 3);
    let list = |browser: &Browser| browser.get("/api/studies").json()["studies"].clone();
    let before = list(&guest);
    assert_eq!(
        (&before[0]["images"], &before[0]["series"]),
        (&2.into(), &1.into())
    );
    let first = house.series(1);

    // One more image of the same series, and another series of another kind.
    let mut report = slice(1, 7, 1);
    report.put(DataElement::new(tags::MODALITY, VR::CS, "MR"));
    let report = file(report, uids::EXPLICIT_VR_LITTLE_ENDIAN);
    house.import(&[image(1, 1, 3), report]);
    house.library.merge_studies(one, &[house.id(3)]).unwrap();
    let target = format!("/api/studies/{}", one.0);
    let exact = || {
        assert_eq!(list(&guest), before);
        let study = guest.get(&target).json();
        let series = study["series"].as_array().unwrap();
        assert_eq!((series.len(), &series[0]["images"]), (1, &2.into()));
        let frame = |series: i64, n: u32| {
            let target = format!("{target}/series/{series}/frames/{n}");
            guest.get(&target).status
        };
        assert_eq!(
            [frame(first, 0), frame(first, 1), frame(first, 2)],
            [200, 200, 404]
        );
        for row in house.library.series(one).unwrap() {
            let picture = guest.get(&format!("{target}/series/{}/picture", row.id.0));
            let shared = row.id.0 == first;
            assert_eq!(picture.status, if shared { 200 } else { 404 });
            assert_eq!(frame(row.id.0, 0), if shared { 200 } else { 404 });
        }
        let web = |target: &str| house.dicomweb("guest", target, "");
        let study = format!("/dicom-web/studies/{}", study_uid(1));
        let count = |target: &str| web(target).json().as_array().map_or(0, Vec::len);
        assert_eq!(count(&format!("{study}/series")), 1);
        assert_eq!(count(&format!("{study}/instances")), 2);
        assert_eq!(count(&format!("{study}/metadata")), 2);
        let parts = web(&study).body;
        let parts = parts.windows(4).filter(|w| w == b"DICM").count();
        assert_eq!(parts, 2);
        for (series, image, status) in [(1, 1, 200), (1, 3, 404), (7, 1, 404)] {
            let uid = format!("{}.{series}", study_uid(1));
            let target = format!("{study}/series/{uid}/instances/{uid}.{image}");
            assert_eq!(web(&target).status, status, "{target}");
        }
        assert_eq!(
            count(&format!("{study}/series/{}.7/instances", study_uid(1))),
            0
        );
        assert_eq!(count("/dicom-web/studies?ModalitiesInStudy=MR"), 0);
        assert_eq!(count("/dicom-web/studies"), 1);
        assert_eq!(
            guest.get("/api/studies?modality=MR").json()["studies"],
            serde_json::json!([])
        );
        let ticket = guest.post(&format!("{target}/ticket"), "").json();
        let zip = guest.get(&format!(
            "/api/download/{}",
            ticket["ticket"].as_str().unwrap()
        ));
        let zip = zip::ZipArchive::new(std::io::Cursor::new(zip.body)).unwrap();
        assert_eq!(zip.len(), 2);
    };
    exact();
    // An account that has the study in an album sees all of it, and only that account.
    let album = house.library.create_album("One").unwrap();
    house.library.add_to_album(album, &[one]).unwrap();
    house.account("whole", Some(vec![album]), false);
    let whole = house.log_in("whole");
    assert_eq!(
        whole.get(&target).json()["series"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    exact();
    // The new images go along when somebody shares it again.
    house.server.share(id, &[one], None).unwrap();
    assert_eq!(list(&guest)[0]["images"], 4);
    // Deleted, and sent again by somebody.
    house.library.delete_studies(&[one]).unwrap();
    house.import(&[image(1, 1, 1)]);
    assert!(seen(&guest).is_empty());
}

/// To the second, by the clock of this computer.
#[test]
fn a_share_ends_at_its_moment() {
    let house = House::new();
    let id = house.account("guest", Some(vec![]), false);
    let guest = house.log_in("guest");
    let one = house.id(1);
    house.server.set_clock(9_000);
    assert!(house.server.share(id, &[one], Some(9_000)).is_err());
    house.server.share(id, &[one], Some(10_000)).unwrap();
    let target = format!("/api/studies/{}/series/{}/frames/0", one.0, house.series(1));
    house.server.set_clock(9_999);
    assert_eq!((guest.get(&target).status, seen(&guest).len()), (200, 1));
    house.server.set_clock(10_000);
    assert_eq!((guest.get(&target).status, seen(&guest).len()), (404, 0));
}

/// What somebody is just taking stops too, and does not look whole.
#[test]
fn a_download_ends_with_the_permission() {
    let house = House::new();
    let mut big = slice(4, 1, 1);
    let side = |tag| DataElement::new(tag, VR::US, PrimitiveValue::from(8192_u16));
    big.put(side(tags::ROWS));
    big.put(side(tags::COLUMNS));
    let pixels: Vec<u16> = vec![7; 8192 * 8192];
    big.put(DataElement::new(
        tags::PIXEL_DATA,
        VR::OW,
        PrimitiveValue::U16(pixels.into()),
    ));
    let study = house.import(&[file(big, uids::EXPLICIT_VR_LITTLE_ENDIAN)]);
    let id = house.account("guest", Some(vec![]), true);
    let take = |stop: &dyn Fn()| {
        house.server.share(id, &[study], None).unwrap();
        let mut stream = connect(house.port);
        let request = format!(
            "GET /dicom-web/studies/{} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n{}\r\n",
            study_uid(4),
            house.port,
            basic("guest", PASSWORD)
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut first = vec![0; 1000];
        stream.read_exact(&mut first).unwrap();
        stop();
        let _ = stream.read_to_end(&mut first);
        // `None` without the end.
        Reply::read(&first).map(|r| r.body.len())
    };
    assert!(take(&|| {}).unwrap() > 100 << 20);
    assert_eq!(take(&|| house.server.unshare(id, study).unwrap()), None);
    let config = AccountConfig {
        name: "guest".into(),
        albums: Some(vec![]),
        files: true,
        until: Some(1_000),
        ..AccountConfig::default()
    };
    let end = || house.server.update_account(id, &config).unwrap();
    assert_eq!(take(&end), None);
}

/// Whoever is logged in when the account ends is out with the next request.
#[test]
fn a_session_ends_with_the_account() {
    let house = House::new();
    let config = AccountConfig {
        name: "guest".into(),
        files: true,
        upload: true,
        until: Some(10_000),
        ..AccountConfig::default()
    };
    house.server.set_clock(9_999);
    house.server.add_account(&config, PASSWORD).unwrap();
    let guest = house.log_in("guest");
    let web = || house.dicomweb("guest", "/dicom-web/studies", "").status;
    assert_eq!((guest.get("/api/studies").status, web()), (200, 200));
    house.server.set_clock(10_000);
    assert_eq!(guest.get("/api/studies").status, 401);
    assert_eq!(send(&guest, &image(4, 1, 1)).status, 401);
    assert_eq!((web(), house.server.sessions()), (403, 0));
    // The session does not come back when the clock is put back.
    house.server.set_clock(9_000);
    assert_eq!(guest.get("/api/studies").status, 401);
}

#[test]
fn an_account_that_has_ended_gets_nothing() {
    let house = House::new();
    let mut config = AccountConfig {
        name: "guest".into(),
        files: true,
        upload: true,
        ..AccountConfig::default()
    };
    let id = house.server.add_account(&config, PASSWORD).unwrap();
    assert_eq!(seen(&house.log_in("guest")).len(), 3);
    config.until = Some(1_000_000);
    house.server.update_account(id, &config).unwrap();
    let log_in = |password| {
        let body = log_in_body("guest", password);
        post(house.port, "/api/login", "", &body)
    };
    let reply = log_in(PASSWORD);
    assert_eq!(reply.status, 403);
    assert!(reply.header("set-cookie").is_none() && reply.text().contains("has ended"));
    assert_eq!(log_in("wrong river 42 stones").status, 401);
    let reply = house.dicomweb("guest", "/dicom-web/studies", "");
    assert_eq!(reply.status, 403);
    wait_for("the log", || {
        let log = house.server.access(20).unwrap();
        log.iter()
            .any(|a| a.action == Action::Ended && a.count == 2)
    });
    // It is still there, and can go on.
    config.until = None;
    house.server.update_account(id, &config).unwrap();
    assert_eq!(seen(&house.log_in("guest")).len(), 3);
}
