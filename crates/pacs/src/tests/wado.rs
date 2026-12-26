//! Nodes that are reached over the web, played by a small server that says what a test wants.

use std::io::{BufRead, BufReader, Write};

use super::peer::{FIND, serve};
use super::*;

/// Status and lines, and the content.
type Reply = (String, Vec<u8>);

fn json(rows: &str) -> Reply {
    let head = "200 OK\r\nContent-Type: application/dicom+json".to_owned();
    (head, rows.as_bytes().to_vec())
}

fn status(line: &str) -> Reply {
    (line.to_owned(), b"no".to_vec())
}

/// Each request on a connection of its own. `script` gets the target and all lines.
fn web(script: impl Fn(&str, &str) -> Reply + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = listener.local_addr().unwrap();
    let script = Arc::new(script);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let script = script.clone();
            std::thread::spawn(move || {
                let mut lines = String::new();
                let mut from = BufReader::new(stream);
                while !lines.ends_with("\r\n\r\n") {
                    if !from.read_line(&mut lines).is_ok_and(|n| n > 0) {
                        return;
                    }
                }
                let target = lines.split(' ').nth(1).unwrap().to_owned();
                let (head, body) = script(&target, &lines);
                let mut stream = from.into_inner();
                let length = body.len();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {head}\r\nContent-Length: {length}\r\n\r\n"
                );
                let _ = stream.write_all(&body);
            });
        }
    });
    format!("http://{at}/rs")
}

fn bytes(object: &InMemDicomObject) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::read(write(dir.path(), "x", object, EXPLICIT)).unwrap()
}

/// As RFC 2046 writes it.
fn many(parts: &[(&str, Vec<u8>)]) -> Reply {
    let mut body = Vec::new();
    for (kind, bytes) in parts {
        body.extend(format!("\r\n--B\r\nContent-Type: {kind}\r\n\r\n").bytes());
        body.extend(bytes);
    }
    body.extend(b"\r\n--B--\r\n");
    let head = "200 OK\r\nContent-Type: multipart/related; type=\"application/dicom\"; boundary=B";
    (head.into(), body)
}

fn add(side: &Side, address: &str, change: impl FnOnce(&mut NodeConfig)) -> NodeId {
    let mut config = NodeConfig::new("Web", "127.0.0.1", 80, "");
    let mut web = NodeWeb::new(address);
    (web.plain, web.query) = (true, true);
    config.web = Some(web);
    config.for_send = false;
    config.retrieve = RetrieveMethod::WadoRs;
    change(&mut config);
    side.service.add_node(&config).unwrap()
}

fn retrieve(side: &Side, node: NodeId, series: Option<String>, all: Option<u32>) -> RetrieveReport {
    let what = RetrieveRequest {
        study_instance_uid: study_uid(1),
        series_instance_uid: series,
        expected: all,
        patient: None,
    };
    side.service.retrieve(node, &what).unwrap().wait().unwrap()
}

/// Nothing is left where objects arrive.
fn nothing_left(side: &Side) {
    assert_eq!(files(&side.library.incoming_dir()), Vec::<PathBuf>::new());
}

#[test]
fn searching() {
    let side = Side::new();
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = asked.clone();
    let address = web(move |target, lines| {
        assert!(lines.contains("\r\nAccept: application/dicom+json"));
        assert!(lines.contains("\r\nAuthorization: Basic YTpi\r\n"), "a:b");
        seen.lock().unwrap().push(target.to_owned());
        let row = |n: u32| {
            format!(
                r#"{{"00080061":{{"vr":"CS","Value":["CT","SR"]}},
                "00100010":{{"vr":"PN","Value":[{{"Alphabetic":"Müller^Anna"}}]}},
                "00100020":{{"vr":"LO","Value":["7"]}},"00100030":{{"vr":"DA"}},
                "0020000D":{{"vr":"UI","Value":["{}"]}},
                "00201208":{{"vr":"IS","Value":[{n}]}}}}"#,
                study_uid(n)
            )
        };
        if target.contains("/series") {
            return json(
                r#"[{"0020000E":{"vr":"UI","Value":["1.2.3"]},"00200011":{"vr":"IS","Value":["4"]},
                "0008103E":{"vr":"LO","Value":["Knee"]},"00080060":{"vr":"CS","Value":["MR"]}}]"#,
            );
        }
        // Two pages, told by a warning, with rows among them that mean nothing.
        match target.contains("offset=3") {
            false => {
                let rows = format!(r#"[{},{},{{"x":1}}]"#, row(1), row(2));
                let (head, body) = json(&rows);
                (format!("{head}\r\nWarning: 299 - \"more\""), body)
            }
            true => json(&format!("[{}]", row(3))),
        }
    });
    let node = add(&side, &address, |c| {
        let web = c.web.as_mut().unwrap();
        web.user = "a".into();
        web.password = Secret::new("b").unwrap();
    });
    let search = StudySearch {
        patient_name: "müller anna".into(),
        date_from: Some("20240101".into()),
        ..Default::default()
    };
    let job = side.service.query(&[node], &search).unwrap();
    let events: Vec<_> = job.events.iter().collect();
    let rows: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            QueryEvent::Study(_, row) => Some(row),
            _ => None,
        })
        .collect();
    let uids: Vec<_> = rows.iter().map(|r| r.study_instance_uid.clone()).collect();
    assert_eq!(uids, [1, 2, 3].map(study_uid));
    assert_eq!(rows[1].patient_name, "Müller^Anna");
    assert_eq!(
        (rows[1].patient_id.as_str(), rows[1].image_count),
        ("7", Some(2))
    );
    assert_eq!(rows[1].modalities, ["CT", "SR"]);
    let end = QueryEvent::NodeDone {
        node,
        rows: 3,
        unusable: 1,
        unchecked: Vec::new(),
        end: QueryEnd::Complete,
    };
    assert_eq!(events.last(), Some(&end));
    assert_eq!(
        *asked.lock().unwrap(),
        [
            "/rs/studies?00100010=m%C3%BCller%2Aanna%2A&00080020=20240101-&includefield=00081030&limit=500",
            "/rs/studies?00100010=m%C3%BCller%2Aanna%2A&00080020=20240101-&includefield=00081030&limit=500&offset=3",
        ]
    );

    // As many as were wanted, and the word that there are more.
    let few = StudySearch {
        limit: Some(1),
        ..search
    };
    let job = side.service.query(&[node], &few).unwrap();
    let last = job.events.iter().last().unwrap();
    assert!(matches!(
        last,
        QueryEvent::NodeDone {
            rows: 1,
            end: QueryEnd::LimitReached,
            ..
        }
    ));
    assert!(asked.lock().unwrap()[2].ends_with("&limit=2"));

    let job = side
        .service
        .query_series(node, &study_uid(1), None)
        .unwrap();
    let events: Vec<_> = job.events.iter().collect();
    let QueryEvent::Series(_, series) = &events[0] else {
        panic!("{events:?}")
    };
    assert_eq!(
        (series.series_number, series.modality.as_str()),
        (Some(4), "MR")
    );
    assert_eq!(series.study_instance_uid, study_uid(1));
    let target = format!("/rs/studies/{}/series?limit=500", study_uid(1));
    assert_eq!(asked.lock().unwrap()[3], target);
}

#[test]
fn servers_that_never_end_or_make_no_sense() {
    let side = Side::new();
    let end = |script: fn(&str, &str) -> Reply| {
        let node = add(&side, &web(script), |c| {
            c.name = format!("n{}", free_port())
        });
        let job = side
            .service
            .query(&[node], &StudySearch::default())
            .unwrap();
        let QueryEvent::NodeDone { rows, end, .. } = job.events.iter().last().unwrap() else {
            panic!()
        };
        (rows, end)
    };
    const ROW: &str = r#"{"0020000D":{"vr":"UI","Value":["1.2.3"]}}"#;
    // The same page again and again, always with the word that there is more.
    let again = end(|_, _| {
        let (head, body) = json(&format!("[{ROW}]"));
        (format!("{head}\r\nWarning: 299 - \"more\""), body)
    });
    // Whether it has more nobody knows, as it does not go on from where it is told to.
    assert_eq!(again, (1, QueryEnd::LimitReached));
    // Neither the number of rows nor the place to go on from means anything to this one. What
    // comes after the rows that were asked for is not even read.
    let all = end(|_, _| {
        json(&format!(
            "[{}{ROW}] and more",
            format!("{ROW},").repeat(2000)
        ))
    });
    assert_eq!(all, (300, QueryEnd::LimitReached));
    let few = end(|target, _| match target.contains("offset") {
        true => json("[]"),
        false => json(&format!("[{}{ROW}]", format!("{ROW},").repeat(9))),
    });
    assert_eq!(few, (10, QueryEnd::Complete));
    // Always new ones.
    let new = end(|target, _| {
        let offset = target
            .rsplit_once("offset=")
            .map_or("0", |o| o.1)
            .to_owned();
        let row = |i| format!(r#"{{"0020000D":{{"vr":"UI","Value":["1.2.{offset}.{i}"]}}}}"#);
        let rows: Vec<_> = (0..500).map(|i| row(i + 1)).collect();
        json(&format!("[{}]", rows.join(",")).replace("1.2.0", "1.2.9"))
    });
    assert_eq!(new, (300, QueryEnd::LimitReached));
    assert_eq!(
        end(|_, _| status("204 No Content")),
        (0, QueryEnd::Complete)
    );
    assert_eq!(end(|_, _| json("[]")), (0, QueryEnd::Complete));
    let failed = |reason| (0, QueryEnd::Failed(reason));
    assert_eq!(end(|_, _| status("401 No")), failed(Reason::Login));
    assert_eq!(end(|_, _| status("404 No")), failed(Reason::NotWeb));
    assert_eq!(end(|_, _| status("500 No")), failed(Reason::WebFailed));
    assert_eq!(end(|_, _| json("{}")), failed(Reason::NotWeb));
    assert_eq!(
        end(|_, _| json(&"[".repeat(100_000))),
        failed(Reason::NotWeb)
    );
    assert_eq!(end(|_, _| json("[1,2]")), (0, QueryEnd::Complete));
    let html = |_: &str, _: &str| {
        (
            "200 OK\r\nContent-Type: text/html".into(),
            b"<html>".to_vec(),
        )
    };
    assert_eq!(end(html), failed(Reason::NotWeb));
}

#[test]
fn a_study_at_once() {
    let side = Side::new();
    let address = web(|target, lines| {
        assert_eq!(target, format!("/rs/studies/{}", study_uid(1)));
        // Like some that do not know the second part.
        if lines.contains("transfer-syntax=*") {
            return status("406 Not Acceptable");
        }
        assert!(lines.contains("\r\nAccept: multipart/related; type=\"application/dicom\"\r\n"));
        let one = |i| ("application/dicom", bytes(&slice(1, 1, i)));
        many(&[one(1), one(2), one(3)])
    });
    let node = add(&side, &address, |_| {});
    let report = retrieve(&side, node, None, Some(3));
    assert_eq!(report.end, RetrieveEnd::Complete);
    assert_eq!((report.counts.received, side.image_count()), (3, 3));
    // It is the origin, as with a DICOM connection, and the rules see them.
    let received = side.activity(ActivityKind::Receive);
    assert_eq!(received[0].node.as_deref(), Some("Web"));
    assert_eq!(received[0].counts.ok, 3);
    // Once more: they are known. The search knew of one more.
    let report = retrieve(&side, node, None, Some(4));
    assert_eq!(report.end, RetrieveEnd::Incomplete(Reason::CountsDisagree));
    assert_eq!(side.image_count(), 3);
    // Without a number from a search, that of the server counts.
    assert_eq!(retrieve(&side, node, None, None).end, RetrieveEnd::Complete);
    nothing_left(&side);
}

#[test]
fn answers_that_are_not_what_was_asked_for() {
    let side = Side::new();
    let run = |side: &Side, series: Option<String>, reply: fn() -> Reply| {
        let node = add(side, &web(move |_, _| reply()), |c| {
            c.name = format!("n{}", free_port());
        });
        let report = retrieve(side, node, series, None);
        nothing_left(side);
        (report.counts.received, report.end)
    };
    let failed = |reason| RetrieveEnd::Failed(reason);
    const KIND: &str = "application/dicom";
    // Another study, another series, no DICOM file, another kind of content.
    let other = run(&side, None, || {
        many(&[
            (KIND, bytes(&slice(1, 1, 1))),
            (KIND, bytes(&slice(2, 1, 1))),
        ])
    });
    assert_eq!(other, (1, failed(Reason::OtherObjects)));
    assert_eq!(side.studies().len(), 1);
    let other = run(&side, Some(series_uid(1, 2)), || {
        many(&[(KIND, bytes(&slice(1, 1, 1)))])
    });
    assert_eq!(other, (0, failed(Reason::OtherObjects)));
    let other = run(&side, None, || many(&[(KIND, b"MZ a program".to_vec())]));
    assert_eq!(other, (0, failed(Reason::OtherObjects)));
    let other = run(&side, None, || {
        many(&[("application/octet-stream", vec![1])])
    });
    assert_eq!(other, (0, failed(Reason::OtherObjects)));
    // Cut off between two objects: the length is right, and still something is missing.
    let cut = run(&side, None, || {
        let (head, mut body) = many(&[(KIND, bytes(&slice(1, 1, 1)))]);
        body.truncate(body.len() - 4);
        (head, body)
    });
    assert_eq!(cut, (1, failed(Reason::ConnectionLost)));
    let cut = run(&side, None, || {
        let (head, mut body) = many(&[(KIND, bytes(&slice(1, 1, 2)))]);
        body.truncate(body.len() - 20);
        (head, body)
    });
    assert_eq!(cut, (0, failed(Reason::ConnectionLost)));
    assert_eq!(side.image_count(), 1);
    // A single object that is not wrapped.
    let one = run(&side, None, || {
        let head = "200 OK\r\nContent-Type: application/dicom".to_owned();
        (head, bytes(&slice(1, 1, 3)))
    });
    assert_eq!(one, (1, RetrieveEnd::Complete));
    assert_eq!(
        run(&side, None, || status("404 No")),
        (0, failed(Reason::NothingFound))
    );
    assert_eq!(
        run(&side, None, || status("403 No")),
        (0, failed(Reason::Login))
    );
    let zip = || {
        (
            "200 OK\r\nContent-Type: application/zip".into(),
            b"PK".to_vec(),
        )
    };
    assert_eq!(run(&side, None, zip), (0, failed(Reason::NotWeb)));
}

fn find_objects(peer: &mut super::peer::Peer) {
    let Some((field, context, id)) = peer.request() else {
        return;
    };
    assert_eq!(field, FIND);
    assert_eq!(
        crate::values::text(&id, tags::STUDY_INSTANCE_UID),
        study_uid(1)
    );
    let row = |tag, uid: String| {
        InMemDicomObject::from_element_iter([DataElement::new(tag, VR::UI, uid)])
    };
    let series = crate::values::text(&id, tags::SERIES_INSTANCE_UID);
    let level = crate::values::text(&id, tags::QUERY_RETRIEVE_LEVEL);
    let rows = match (level.as_str(), series.rsplit('.').next().unwrap()) {
        ("SERIES", _) => vec![1, 2]
            .into_iter()
            .map(|s| row(tags::SERIES_INSTANCE_UID, series_uid(1, s)))
            .collect(),
        ("IMAGE", series) => {
            let series = series.parse().unwrap();
            (1..=5)
                .map(|i| row(tags::SOP_INSTANCE_UID, sop_uid(1, series, i)))
                .collect::<Vec<_>>()
        }
        _ => panic!("{level}"),
    };
    peer.matches(context, &rows);
    peer.respond(context, FIND, 0, None, false);
    peer.end();
}

/// The way of Horos: the node tells which objects there are, and each one is fetched.
#[test]
fn one_object_after_the_other() {
    let side = Side::new();
    let port = serve(find_objects);
    let missing = Arc::new(Mutex::new(String::new()));
    let gone = missing.clone();
    let address = web(move |target, _| {
        let object = target.split("objectUID=").nth(1).unwrap();
        let object = object.split('&').next().unwrap();
        let mut numbers = object.rsplit('.').map(|n| n.parse().unwrap());
        let (image, series) = (numbers.next().unwrap(), numbers.next().unwrap());
        let expected = format!(
            "/rs?requestType=WADO&studyUID={}&seriesUID={}&objectUID={object}&\
             contentType=application%2Fdicom",
            study_uid(1),
            series_uid(1, series)
        );
        assert_eq!(target, expected);
        if object == *gone.lock().unwrap() {
            return status("404 No");
        }
        let head = "200 OK\r\nContent-Type: application/dicom".to_owned();
        (head, bytes(&slice(1, series, image)))
    });
    let node = add(&side, &address, |c| {
        (c.port, c.ae_title) = (port, "PEER".into());
        c.retrieve = RetrieveMethod::WadoUri;
        c.web.as_mut().unwrap().query = false;
    });
    let report = retrieve(&side, node, Some(series_uid(1, 2)), Some(5));
    assert_eq!((report.end, side.image_count()), (RetrieveEnd::Complete, 5));
    let report = retrieve(&side, node, None, Some(10));
    assert_eq!(
        (report.end, side.image_count()),
        (RetrieveEnd::Complete, 10)
    );
    // One that is missing is not passed over in silence.
    *missing.lock().unwrap() = sop_uid(1, 1, 3);
    let report = retrieve(&side, node, None, Some(10));
    assert_eq!(report.end, RetrieveEnd::Incomplete(Reason::CountsDisagree));
    assert_eq!((report.counts.received, report.counts.failed), (9, 1));
    nothing_left(&side);
}

#[test]
fn an_object_that_is_another_one() {
    let side = Side::new();
    let port = serve(find_objects);
    // Always the same object, whichever is asked for.
    let address = web(|_, _| {
        let head = "200 OK\r\nContent-Type: application/dicom".to_owned();
        (head, bytes(&slice(1, 1, 1)))
    });
    let node = add(&side, &address, |c| {
        (c.port, c.ae_title) = (port, "PEER".into());
        c.retrieve = RetrieveMethod::WadoUri;
        c.web.as_mut().unwrap().query = false;
    });
    let report = retrieve(&side, node, Some(series_uid(1, 1)), Some(5));
    assert_eq!(report.end, RetrieveEnd::Incomplete(Reason::CountsDisagree));
    assert_eq!((report.counts.received, report.counts.failed), (1, 4));
    nothing_left(&side);
}

#[test]
fn cancelled_while_the_server_says_nothing() {
    let side = Side::new();
    let address = web(|_, _| {
        std::thread::sleep(Duration::from_secs(30));
        status("200 OK")
    });
    let node = add(&side, &address, |_| {});
    let what = RetrieveRequest {
        study_instance_uid: study_uid(1),
        series_instance_uid: None,
        expected: None,
        patient: None,
    };
    let job = side.service.retrieve(node, &what).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let start = Instant::now();
    job.cancel();
    assert_eq!(job.wait().unwrap().end, RetrieveEnd::Cancelled);
    assert!(start.elapsed() < Duration::from_secs(5));
    // Nor does it hold up the end of the program.
    let _job = side.service.retrieve(node, &what).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let start = Instant::now();
    side.close();
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn testing_a_node() {
    let side = Side::new();
    let test = |config: &NodeConfig| {
        let answer = side.service.test_node(config).unwrap();
        answer.recv_timeout(Duration::from_secs(20)).unwrap()
    };
    let config = |address: String, query: bool| {
        let mut config = NodeConfig::new("Web", "127.0.0.1", 80, "PEER");
        let mut web = NodeWeb::new(address);
        (web.plain, web.query) = (true, query);
        config.web = Some(web);
        config.for_send = false;
        config.retrieve = RetrieveMethod::WadoRs;
        config
    };
    let good = web(|target, _| match target.starts_with("/rs/studies?") {
        true => json("[]"),
        false => status("404 No"),
    });
    assert_eq!(test(&config(good.clone(), true)), Ok(()));
    let bad = config(web(|_, _| status("401 No")), true);
    assert_eq!(test(&bad), Err(Reason::Login));
    let closed = config(format!("http://127.0.0.1:{}/", free_port()), true);
    assert_eq!(test(&closed), Err(Reason::CannotConnect));
    // With a DICOM connection beside it both have to work.
    let mut both = config(good, false);
    both.port = free_port();
    assert_eq!(test(&both), Err(Reason::CannotConnect));
    let sink = Sink::new();
    both.port = sink.port;
    assert_eq!(test(&both), Ok(()));
}

#[test]
fn what_is_kept_of_a_node() {
    let side = Side::new();
    let node = add(&side, "https://pacs.example/dicom-web", |c| {
        let web = c.web.as_mut().unwrap();
        web.user = "ward".into();
        web.password = Secret::new("open sesame").unwrap();
        web.certificate = Some([7; 32]);
        web.plain = false;
    });
    let file = std::fs::read(side.library.root().join(crate::db::FILE_NAME)).unwrap();
    let wal = side.library.root().join("pacs.sqlite-wal");
    let all = [file, std::fs::read(wal).unwrap_or_default()].concat();
    assert!(!all.windows(6).any(|w| w == b"sesame"));
    let config = side.service.nodes().unwrap()[0].config.clone();
    assert!(!format!("{config:?}").contains("sesame"));
    assert_eq!(config.web.as_ref().unwrap().certificate, Some([7; 32]));
    let password = |side: &Side| {
        let node = side.service.nodes().unwrap().remove(0);
        node.config.web.unwrap().password.open()
    };
    assert_eq!(password(&side).as_deref(), Some("open sesame"));
    let side = side.restart();
    assert_eq!(password(&side).as_deref(), Some("open sesame"));

    // What cannot work or is not safe is refused at once.
    let wrong = |change: fn(&mut NodeConfig)| {
        let mut config = config.clone();
        change(&mut config);
        let refused = side.service.update_node(node, &config).unwrap_err();
        assert!(matches!(refused, Error::Invalid(_)));
    };
    wrong(|c| c.web = None);
    wrong(|c| c.retrieve = RetrieveMethod::Get);
    wrong(|c| c.for_send = true);
    wrong(|c| c.web.as_mut().unwrap().address = "http://pacs.example/".into());
    wrong(|c| c.web.as_mut().unwrap().address = "https://a:b@pacs.example/".into());
    wrong(|c| c.web.as_mut().unwrap().address = "file:///c:/".into());
    wrong(|c| c.web.as_mut().unwrap().user = "a\r\nX: y".into());
    wrong(|c| {
        let web = c.web.as_mut().unwrap();
        (web.address, web.plain) = ("http://pacs.example/".into(), true);
    });
}

/// Another server than the one of the node is not even asked.
#[test]
fn passed_on_to_another_server() {
    let side = Side::new();
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = asked.clone();
    let other = web(move |target, _| {
        seen.lock().unwrap().push(target.to_owned());
        json("[]")
    });
    let end = |address: &str| {
        let node = add(&side, address, |c| {
            c.name = format!("n{}", free_port());
            let web = c.web.as_mut().unwrap();
            (web.user, web.password) = ("a".into(), Secret::new("b").unwrap());
        });
        let job = side.service.query(&[node], &StudySearch::default());
        match job.unwrap().events.iter().last().unwrap() {
            QueryEvent::NodeDone { end, .. } => end,
            _ => panic!(),
        }
    };
    let moved = |to: String| {
        web(move |target, _| match target.starts_with("/rs/studies") {
            true => (format!("302 Found\r\nLocation: {to}"), Vec::new()),
            false => json("[]"),
        })
    };
    let elsewhere = QueryEnd::Failed(Reason::OtherServer);
    let what = other.replace("/rs", "/other?do=this");
    for to in [format!("{other}/studies"), what] {
        assert_eq!(end(&moved(to)), elsewhere);
    }
    assert!(asked.lock().unwrap().is_empty());
    assert_eq!(end(&moved("/new/studies".into())), QueryEnd::Complete);
}

/// A login leaves this computer only over https://.
#[test]
fn a_login_without_protection() {
    let side = Side::new();
    let secret = |web: &mut NodeWeb| {
        web.user = "ward".into();
        web.password = Secret::new("open sesame").unwrap();
    };
    let node = add(&side, "https://192.0.2.1/dicom-web", |c| {
        secret(c.web.as_mut().unwrap());
    });
    let config = side.service.nodes().unwrap()[0].config.clone();
    let mut open = config.clone();
    open.web.as_mut().unwrap().address = "http://192.0.2.1/dicom-web".into();
    let refused = side.service.update_node(node, &open).unwrap_err();
    assert!(matches!(refused, Error::Invalid(_)));
    let mut nobody = open.clone();
    let web = nobody.web.as_mut().unwrap();
    (web.user, web.password) = (String::new(), Secret::default());
    side.service.update_node(node, &nobody).unwrap();
    // On this computer nobody is on the way.
    let mut here = open;
    here.web.as_mut().unwrap().address = "http://127.0.0.1:8042/dicom-web".into();
    side.service.update_node(node, &here).unwrap();

    // One that an earlier version has stored says why it does not work.
    let db = rusqlite::Connection::open(side.library.root().join(crate::db::FILE_NAME)).unwrap();
    let sql = "UPDATE node SET web = replace(web, '127.0.0.1:8042', '192.0.2.1')";
    assert_eq!(db.execute(sql, []).unwrap(), 1);
    drop(db);
    let side = side.restart();
    let job = side.service.query(&[node], &StudySearch::default());
    let last = job.unwrap().events.iter().last();
    let failed = QueryEnd::Failed(Reason::OpenLogin);
    assert!(matches!(last, Some(QueryEvent::NodeDone { end, .. }) if end == failed));
}

/// The table as the version before this one made it.
#[test]
fn nodes_of_the_version_before() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pacs.sqlite");
    drop(crate::db::Db::open(&path).unwrap());
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(
        "ALTER TABLE node DROP COLUMN web;
         INSERT INTO node (name, host, port, ae_title, retrieve, for_query, for_send)
         VALUES ('Old', 'h', 104, 'OLD', '\"Move\"', 1, 1);
         PRAGMA user_version = 1;",
    )
    .unwrap();
    drop(old);
    for _ in 0..2 {
        let nodes = crate::db::Db::open(&path).unwrap().nodes().unwrap();
        let config = &nodes[0].config;
        assert_eq!((config.name.as_str(), &config.web), ("Old", &None));
        assert_eq!(config.retrieve, RetrieveMethod::Move);
    }
}
