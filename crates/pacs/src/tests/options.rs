//! What is set for a node, and the list of nodes as a file.

use dicom_object::OpenFileOptions;
use viewer_dicom_core::DicomFile;

use super::transcode::{RLE, rle_slice};
use super::*;

const JPEG_2000: &str = uids::JPEG2000_LOSSLESS;

/// Large enough that compressing makes it smaller.
fn large_slice() -> InMemDicomObject {
    let mut o = slice(1, 1, 1);
    let us = |tag, v: u16| DataElement::new(tag, VR::US, PrimitiveValue::from(v));
    o.put(us(tags::ROWS, 128));
    o.put(us(tags::COLUMNS, 128));
    let pixels: Vec<u16> = (0..128 * 128u32).map(|v| (v / 16 % 700) as u16).collect();
    let pixels = PrimitiveValue::U16(pixels.into());
    o.put(DataElement::new(tags::PIXEL_DATA, VR::OW, pixels));
    o
}

fn with(name: &str, port: u16, send_as: SendFormat) -> NodeConfig {
    let mut config = NodeConfig::new(name, "127.0.0.1", port, "SINK");
    config.options.send_as = send_as;
    config
}

#[test]
fn files_are_sent_as_the_node_wants_them() {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let paths = [
        write(dir.path(), "large", &large_slice(), EXPLICIT),
        write(dir.path(), "rle", &rle_slice(1, 2), RLE),
        write(dir.path(), "sr", &report(1, 2, 1), EXPLICIT),
    ];
    let pixels = |path: &Path| {
        let file = DicomFile::open(path).unwrap();
        file.decode_stored(0).unwrap().data
    };
    let expected = [pixels(&paths[0]), pixels(&paths[1])];
    let study = side.import(&paths);
    let uids = [sop_uid(1, 1, 1), sop_uid(1, 1, 2), sop_uid(1, 2, 1)];
    for (send_as, plain_only, syntaxes) in [
        (SendFormat::Stored, false, [EXPLICIT, RLE, EXPLICIT]),
        (SendFormat::ExplicitVr, false, [EXPLICIT; 3]),
        (SendFormat::ImplicitVr, false, [IMPLICIT; 3]),
        (SendFormat::Jpeg2000, false, [JPEG_2000, RLE, EXPLICIT]),
        (SendFormat::Jpeg2000, true, [EXPLICIT; 3]),
    ] {
        let sink = if plain_only {
            Sink::uncompressed_only()
        } else {
            Sink::new()
        };
        let name = format!("{send_as:?} {plain_only}");
        let config = with(&name, sink.port, send_as);
        let node = side.service.add_node(&config).unwrap();
        let job = side.service.send_study(study, node, Schedule::Now).unwrap();
        assert!(side.finished(job).counts.is_complete(), "{name}");
        let received = files(sink.dir());
        assert_eq!(received.len(), 3);
        for path in received {
            let meta = OpenFileOptions::new().open_file(&path).unwrap();
            let meta = meta.meta();
            let uid = meta.media_storage_sop_instance_uid.trim_end_matches('\0');
            let n = uids.iter().position(|u| u == uid).unwrap();
            let syntax = meta.transfer_syntax.trim_end_matches('\0');
            assert_eq!(syntax, syntaxes[n], "{name} {n}");
            if let Some(expected) = expected.get(n) {
                assert!(pixels(&path) == *expected, "{name} {n}");
            }
        }
    }
}

/// A node that takes the connection and then says nothing.
#[test]
fn a_silent_node_is_left_after_its_limit() {
    let side = Side::new();
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    let mut config = NodeConfig::new("silent", "127.0.0.1", port, "SILENT");
    (config.options.connect_limit, config.options.answer_limit) = (1, 1);
    let start = Instant::now();
    let answer = side.service.test_node(&config).unwrap().recv().unwrap();
    assert_eq!(answer, Err(Reason::TimedOut));
    // Much sooner than with the usual one of 30 seconds.
    assert!(start.elapsed() < Duration::from_secs(20));
}

#[test]
fn options_are_kept_and_checked() {
    let side = Side::new();
    let mut config = with("one", 104, SendFormat::Jpeg2000);
    config.options.character_set = Some("ISO_IR 144".into());
    config.options.answer_limit = 300;
    let id = side.service.add_node(&config).unwrap();
    let plain = NodeConfig::new("two", "127.0.0.1", 105, "TWO");
    let other = side.service.add_node(&plain).unwrap();
    let side = side.restart();
    let configs = || side.service.nodes().unwrap().into_iter().map(|n| n.config);
    assert_eq!(configs().collect::<Vec<_>>(), [config.clone(), plain]);
    type Stored = std::collections::BTreeMap<i64, NodeOptions>;
    let stored = || {
        let all: Stored = side.service.shared().db.stored("node-options").unwrap();
        all.into_keys().collect::<Vec<_>>()
    };
    assert_eq!(stored(), [id.0]);

    type Change = fn(&mut NodeOptions);
    let bad: [Change; 4] = [
        |o| o.connect_limit = 0,
        |o| o.answer_limit = 3601,
        |o| o.character_set = Some("ISO_IR 999".into()),
        |o| o.character_set = Some(String::new()),
    ];
    for change in bad {
        let mut wrong = config.clone();
        change(&mut wrong.options);
        let refused = side.service.update_node(id, &wrong);
        assert!(matches!(refused, Err(Error::Invalid(_))));
    }
    for set in CHARACTER_SETS {
        config.options.character_set = Some(set.into());
        side.service.update_node(id, &config).unwrap();
    }
    side.service.remove_node(id).unwrap();
    assert_eq!(stored(), [] as [i64; 0]);
    side.service.remove_node(other).unwrap();
    assert!(side.service.remove_node(other).is_err());
}

fn full_list() -> Vec<NodeConfig> {
    let mut one = with("Archive", 11112, SendFormat::ImplicitVr);
    one.tls = Some(NodeTls {
        server_name: Some("pacs.example".into()),
        ..NodeTls::default()
    });
    one.retrieve = RetrieveMethod::Move;
    one.for_query = false;
    let mut two = NodeConfig::new("Web \u{fc}ber", "192.0.2.5", 104, "WEB");
    two.retrieve = RetrieveMethod::WadoRs;
    let mut web = NodeWeb::new("https://192.0.2.5/dicom-web");
    (web.user, web.query) = ("reader".into(), true);
    two.web = Some(web);
    let mut three = NodeConfig::new("Open", "192.0.2.6", 104, "OPEN");
    three.retrieve = RetrieveMethod::WadoUri;
    let mut web = NodeWeb::new("http://192.0.2.6/wado");
    web.plain = true;
    three.web = Some(web);
    vec![one, two, three]
}

#[test]
fn a_list_of_nodes_is_written_and_read() {
    let nodes = full_list();
    let read = read_nodes(write_nodes(&nodes).as_bytes()).unwrap();
    assert_eq!((read.nodes, read.unusable), (nodes.clone(), 0));

    let side = Side::new();
    side.service.add_node(&nodes[1]).unwrap();
    let list = NodeList {
        nodes: [&nodes[..], &nodes[..1]].concat(),
        unusable: 0,
    };
    assert_eq!(side.service.add_nodes(&list).unwrap(), 2);
    assert_eq!(side.service.add_nodes(&list).unwrap(), 0);
    assert_eq!(side.service.nodes().unwrap().len(), 3);
}

/// Passwords, keys and what the user has agreed to here.
#[test]
fn a_list_has_no_secrets() {
    let mut nodes = full_list();
    let secret = Secret::new("open sesame").unwrap();
    let web = nodes[1].web.as_mut().unwrap();
    web.password = secret.clone();
    web.certificate = Some([7; 32]);
    let tls = nodes[0].tls.as_mut().unwrap();
    tls.roots = Some("/private/roots.pem".into());
    tls.identity = Some(TlsIdentity {
        certificate: "/private/cert.pem".into(),
        key: "/private/key.pem".into(),
    });
    let text = write_nodes(&nodes);
    let stored = serde_json::to_string(&secret).unwrap();
    for word in [
        "sesame",
        stored.trim_matches('"'),
        "password",
        "/private",
        "7,",
    ] {
        assert!(!text.contains(word), "{word}");
    }
    // It stays encrypted, and trusts nobody whom the user has not chosen there.
    let read = read_nodes(text.as_bytes()).unwrap().nodes;
    assert_eq!(read, full_list());
}

#[test]
fn a_damaged_list_adds_nothing_wrong() {
    let is_refused = |text: &[u8]| matches!(read_nodes(text), Err(Error::Invalid(_)));
    let list = |nodes: &str| format!(r#"{{"format":"dicom-nodes","version":1,"nodes":[{nodes}]}}"#);
    assert!(is_refused(b""));
    assert!(is_refused(b"\xFF\xFE{"));
    assert!(is_refused(b"[]"));
    assert!(is_refused(&vec![b' '; MOST_LIST_BYTES + 1]));
    assert!(is_refused(list("").replace("dicom", "other").as_bytes()));
    assert!(is_refused(list("").replace(":1", ":2").as_bytes()));
    assert!(is_refused(list(&"[".repeat(100_000)).as_bytes()));
    let many = vec!["{}"; 10_001].join(",");
    assert!(is_refused(list(&many).as_bytes()));
    let of = |nodes: &str| {
        let read = read_nodes(list(nodes).as_bytes()).unwrap();
        (read.nodes.len(), read.unusable)
    };
    assert_eq!(of(""), (0, 0));
    let good = r#"{"name":"A","host":"192.0.2.1","ae_title":"A"}"#;
    // With a mark at the beginning, as some editors write, and with a field of later versions.
    let marked = [b"\xEF\xBB\xBF", list(good).as_bytes()].concat();
    assert_eq!(read_nodes(&marked).unwrap().nodes[0].port, 104);
    assert_eq!(of(&good.replace("{", r#"{"later":[1],"#)), (1, 0));
    for (from, to) in [
        (r#""A","host""#, r#""","host""#),
        ("192.0.2.1", "not a host"),
        ("192.0.2.1", ""),
        (
            r#""ae_title":"A""#,
            r#""ae_title":"A TITLE THAT IS TOO LONG""#,
        ),
        (r#""host""#, r#""port":0,"host""#),
        (r#""host""#, r#""options":{"answer_limit":0},"host""#),
        (r#""host""#, r#""retrieve":"WadoRs","host""#),
        (
            r#""host""#,
            r#""web":{"address":"https://me:secret@192.0.2.1/"},"host""#,
        ),
        (r#""A","host""#, r#""A\u0007","host""#),
        (r#""A","host""#, &format!(r#""{}","host""#, "A".repeat(513))),
    ] {
        assert!(good.contains(from));
        let nodes = [good.replacen(from, to, 1), good.into()].join(",");
        assert_eq!(of(&nodes), (1, 1), "{to}");
    }
}

/// With a program that shares no code with this one:
/// `PYNETDICOM_PYTHON=… cargo test -p viewer-pacs -- --ignored pynetdicom`
#[test]
#[ignore = "needs a Python with pynetdicom"]
fn pynetdicom_takes_and_answers_as_it_is_set() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::{Command, Stdio};

    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    // The second is too small to get smaller.
    let study = side.import(&[
        write(dir.path(), "large", &large_slice(), EXPLICIT),
        write(dir.path(), "small", &slice(1, 1, 2), EXPLICIT),
        write(dir.path(), "sr", &report(1, 2, 1), EXPLICIT),
    ]);
    let port = free_port();
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tests/pynetdicom_takes.py");
    let mut takes = Command::new(std::env::var("PYNETDICOM_PYTHON").unwrap())
        .args(["-I", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(takes.stdin.take().unwrap(), "{port} 3").unwrap();
    let mut said = BufReader::new(takes.stdout.take().unwrap());
    let mut ready = String::new();
    said.read_line(&mut ready).unwrap();
    assert_eq!(ready.trim(), "ready");

    let mut config = NodeConfig::new("taker", "127.0.0.1", port, "TAKER");
    config.options.send_as = SendFormat::Jpeg2000;
    config.options.character_set = Some("ISO_IR 144".into());
    let node = side.service.add_node(&config).unwrap();
    let job = side.service.send_study(study, node, Schedule::Now).unwrap();
    assert!(side.finished(job).counts.is_complete());
    let search = StudySearch {
        patient_name: "Иванов".into(),
        ..Default::default()
    };
    let query = side.service.query(&[node], &search).unwrap();
    let names: Vec<_> = query
        .events
        .iter()
        .filter_map(|event| match event {
            QueryEvent::Study(_, study) => Some(study.patient_name.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(names, ["Иванов^Пётр"]);

    let mut rest = String::new();
    said.read_to_string(&mut rest).unwrap();
    assert!(takes.wait().unwrap().success());
    let came = |image: String, syntax: &str| format!("{image} {syntax}");
    // The letters one by one, as the code page numbers them.
    let mut expected = vec!["ISO_IR 144 b8d2d0ddded22a Иванов*".to_owned()];
    let mut objects = vec![
        came(sop_uid(1, 1, 1), JPEG_2000),
        came(sop_uid(1, 1, 2), EXPLICIT),
        came(sop_uid(1, 2, 1), IMPLICIT),
    ];
    objects.sort();
    expected.extend(objects);
    assert_eq!(rest.lines().collect::<Vec<_>>(), expected);
}
