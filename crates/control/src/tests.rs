//! Addresses and calls, good ones and those that somebody makes to get in.

use crate::*;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

fn study(patient: &str, id: &str, uid: &str, accession: &str) -> Order {
    Order::Study {
        patient_id: patient.into(),
        study_id: id.into(),
        study_uid: uid.into(),
        accession_number: accession.into(),
    }
}

#[test]
fn addresses() {
    // The first two are those of the documentation of Horos and OsiriX.
    for (text, expected) in [
        (
            "horos://?methodName=DisplayStudy&PatientID=1100697&StudyID=A10043712203",
            study("1100697", "A10043712203", "", ""),
        ),
        (
            "osirix://?methodName=displaystudy",
            study("", "", "", ""), // Refused below: a method is written as it is.
        ),
        (
            "DICOM-Viewer:///?methodName=DisplayStudy&StudyInstanceUID=1.2.3&patientid=a%26b+c",
            study("a&b c", "", "1.2.3", ""),
        ),
        (
            "dicom-viewer:?AccessionNumber=7%2F1&methodName=DisplayStudy#x",
            study("", "", "", "7/1"),
        ),
        (
            "horos://?methodName=DisplaySeries&SeriesInstanceUID=1.2",
            Order::Series {
                patient_id: String::new(),
                series_uid: "1.2".into(),
            },
        ),
        (
            "horos://?methodName=DisplayStudyListByPatientName&PatientName=M%C3%BCller%5EAnna",
            Order::Patient {
                name: "M\u{fc}ller^Anna".into(),
                id: String::new(),
            },
        ),
    ] {
        match text.contains("displaystudy") {
            true => assert_eq!(address(text), Err(Wrong::Method)),
            false => assert_eq!(address(text), Ok(expected), "{text}"),
        }
    }
    let long = format!(
        "horos://?methodName=DisplayStudy&StudyID={}",
        "1".repeat(257)
    );
    let longer = format!("horos://?{}", "a".repeat(3000));
    for (text, wrong) in [
        ("", Wrong::Form),
        ("http://?methodName=DisplayStudy&StudyID=1", Wrong::Form),
        (
            "horos://evil/?methodName=DisplayStudy&StudyID=1",
            Wrong::Form,
        ),
        ("horos://?methodName=DisplayStudy\n&StudyID=1", Wrong::Form),
        (
            "horos://?methodName=DisplayStudy&methodName=DisplaySeries",
            Wrong::Form,
        ),
        (longer.as_str(), Wrong::Form),
        ("horos://?StudyID=1", Wrong::Method),
        // What Horos also has, and what is not offered here.
        ("horos://?methodName=KillOsiriX", Wrong::Method),
        (
            "horos://?methodName=DownloadURL&URL=http://x/",
            Wrong::Method,
        ),
        (
            "horos://?methodName=FindObject&request=1&table=Study&execute=Delete",
            Wrong::Method,
        ),
        ("horos://?methodName=Retrieve&serverName=x", Wrong::Method),
        ("horos://?methodName=DisplayStudy", Wrong::Values),
        (
            "horos://?methodName=DisplayStudy&PatientID=1",
            Wrong::Values,
        ),
        (
            "horos://?methodName=DisplayStudy&StudyID=1&StudyID=2",
            Wrong::Values,
        ),
        (
            "horos://?methodName=DisplayStudy&StudyID=1&Other=2",
            Wrong::Values,
        ),
        (
            "horos://?methodName=DisplayStudy&StudyInstanceUID=1.2%27",
            Wrong::Values,
        ),
        (
            "horos://?methodName=DisplayStudy&StudyID=1%00",
            Wrong::Values,
        ),
        (
            "horos://?methodName=DisplayStudyListByPatientName&PatientName=+",
            Wrong::Values,
        ),
        (long.as_str(), Wrong::Values),
    ] {
        assert_eq!(address(text), Err(wrong), "{text}");
    }
    let secret = address("horos://?methodName=DisplayStudy&PatientID=NAME&StudyID=1").unwrap();
    assert!(!format!("{secret:?}").contains("NAME"));
}

/// As `xmlrpc.client.dumps(({"PatientID": "a&b", "StudyID": "7"},), "DisplayStudy")` of Python
/// writes it.
const CALL: &str = "<?xml version='1.0'?>\n<methodCall>\n<methodName>DisplayStudy</methodName>\n\
    <params>\n<param>\n<value><struct>\n<member>\n<name>PatientID</name>\n<value><string>a&amp;b\
    </string></value>\n</member>\n<member>\n<name>StudyID</name>\n<value><string>7</string></value>\
    \n</member>\n</struct></value>\n</param>\n</params>\n</methodCall>\n";

fn server() -> (Server, Receiver<Order>) {
    let (sender, orders) = channel();
    let server = Server::start(0, TOKEN, move |asked| {
        let answer = match &asked.order {
            Order::Study { study_id, .. } if study_id == "7" => Ok(Answer {
                studies: vec!["1.2.3".into()],
            }),
            _ => Err(NotDone::NotFound),
        };
        sender.send(asked.order).unwrap();
        asked.answer.send(answer).is_ok()
    });
    (server.unwrap(), orders)
}

fn raw(server: &Server, request: &str) -> String {
    let mut stream = TcpStream::connect(server.address()).unwrap();
    let _ = stream.write_all(request.as_bytes());
    let mut out = String::new();
    let _ = stream.read_to_string(&mut out);
    out
}

fn call(server: &Server, lines: &str, body: &str) -> String {
    let (host, length) = (server.address(), body.len());
    let request = format!(
        "POST /RPC2 HTTP/1.1\r\nHost: {host}\r\nContent-Type: text/xml\r\n\
         Content-Length: {length}\r\n{lines}\r\n{body}"
    );
    raw(server, &request)
}

#[test]
fn calls() {
    let (server, orders) = server();
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    let answer = call(&server, &bearer, CALL);
    assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
    assert!(answer.contains("<name>error</name><value><string>0</string></value>"));
    assert!(answer.contains("<name>studyInstanceUID</name><value><string>1.2.3</string>"));
    assert_eq!(orders.try_recv(), Ok(study("a&b", "7", "", "")));
    // As the password of any user: printf 'viewer:TOKEN' | base64.
    let basic = "Authorization: Basic \
                 dmlld2VyOjAxMjM0NTY3ODlhYmNkZWYwMTIzNDU2Nzg5YWJjZGVm\r\n";
    let other = CALL.replace("<string>7</string>", "8");
    assert!(call(&server, basic, &other).contains("<string>-1</string>"));
    assert_eq!(orders.try_recv(), Ok(study("a&b", "8", "", "")));

    let fault = |body: &str, code: &str| {
        let answer = call(&server, &bearer, body);
        assert!(answer.contains(&format!("<int>{code}</int>")), "{answer}");
    };
    fault(&CALL.replace("DisplayStudy", "KillOsiriX"), "-32601");
    fault(&CALL.replace("StudyID", "Path"), "-32602");
    fault(&CALL.replace("string>", "base64>"), "-32602");
    fault("<methodCall>", "-32700");
    let bomb = "<!DOCTYPE x [<!ENTITY a \"aaaa\"><!ENTITY b \"&a;&a;\">]>";
    fault(
        &CALL.replace("<methodCall>", &format!("{bomb}<methodCall>")),
        "-32700",
    );
    fault(
        &format!("<methodCall>{}</methodCall>", "<a/>".repeat(1000)),
        "-32700",
    );
    fault(&"<a>".repeat(5000), "-32700");
    assert!(orders.try_recv().is_err());
}

#[test]
fn nobody_else_gets_in() {
    let (server, orders) = server();
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    let status = |answer: String| answer.get(9..12).unwrap_or_default().to_owned();
    for (lines, expected) in [
        (String::new(), "401"),
        (bearer.replace('f', "e"), "401"),
        ("Authorization: Bearer \r\n".into(), "401"),
        ("Authorization: Basic Og==\r\n".into(), "401"),
        (format!("Authorization: Digest {TOKEN}\r\n"), "401"),
        // From a page, whatever it knows.
        (format!("{bearer}Origin: http://127.0.0.1\r\n"), "403"),
        (format!("{bearer}Sec-Fetch-Site: cross-site\r\n"), "403"),
        (format!("{bearer}Content-Length: 1\r\n"), "400"),
        (format!("{bearer}Transfer-Encoding: chunked\r\n"), "411"),
        (format!("{bearer}X : y\r\n"), "400"),
        (format!("{bearer}X: {}\r\n", "x".repeat(20_000)), "431"),
    ] {
        assert_eq!(status(call(&server, &lines, CALL)), expected, "{lines}");
    }
    let port = server.address().port();
    let request = |first: &str, host: &str, kind: &str, length: &str| {
        format!(
            "{first} HTTP/1.1\r\nHost: {host}\r\nContent-Type: {kind}\r\n{length}{bearer}\r\n{CALL}"
        )
    };
    let own = format!("localhost:{port}");
    let length = format!("Content-Length: {}\r\n", CALL.len());
    let ask = |text: String| status(raw(&server, &text));
    // A name of somebody else that leads to this computer.
    let other = format!("evil.example:{port}");
    assert_eq!(ask(request("POST /", &other, "text/xml", &length)), "421");
    assert_eq!(ask(request("GET /", &own, "text/xml", &length)), "405");
    assert_eq!(ask(request("POST /x", &own, "text/xml", &length)), "404");
    assert_eq!(ask(request("POST /", &own, "text/plain", &length)), "415");
    let much = "Content-Length: 99999\r\n";
    assert_eq!(ask(request("POST /", &own, "text/xml", much)), "413");
    assert_eq!(ask(request("POST /", &own, "text/xml", "")), "411");
    assert!(orders.try_recv().is_err());
    assert_eq!(ask(request("POST /", &own, "text/xml", &length)), "200");
    assert!(orders.try_recv().is_ok());
    assert!(Server::start(0, "short", |_| true).is_err());
}

#[test]
fn slow_and_many() {
    let (server, _orders) = server();
    // They say nothing, or stop in the middle. They are sent away, and others get in again.
    let begun = Instant::now();
    let mut open: Vec<TcpStream> = Vec::new();
    for _ in 0..20 {
        let mut stream = TcpStream::connect(server.address()).unwrap();
        let _ = stream.write_all(b"POST / HTTP/1.1\r\nHo");
        open.push(stream);
    }
    for mut stream in open {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let mut out = Vec::new();
        let _ = stream.read_to_end(&mut out);
        assert!(out.is_empty());
    }
    assert!(begun.elapsed() < Duration::from_secs(8));
    std::thread::sleep(Duration::from_millis(300));
    let bearer = format!("Authorization: Bearer {TOKEN}\r\n");
    assert!(call(&server, &bearer, CALL).contains("1.2.3"));
    // The port is free after the end.
    let address = server.address();
    drop(server);
    std::thread::sleep(Duration::from_millis(500));
    assert!(TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_err());
}

#[test]
fn tokens() {
    let [a, b] = [new_token().unwrap(), new_token().unwrap()];
    assert!(a.len() == 32 && a != b);
}
