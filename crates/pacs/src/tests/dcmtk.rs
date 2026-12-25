//! Interoperability with DCMTK command line tools, on loopback only.
//!
//! Ignored because the tools are not part of this repository. Run with
//! `VIEWER_NET_DCMTK_BIN=<directory> cargo test -p viewer-pacs dcmtk -- \
//! --ignored --nocapture --test-threads 1`; the directory has echoscu,
//! storescu, dcmqrscp and dcmdump. Everything with dcmqrscp needs macOS, where
//! the tool is confined to loopback.

#[cfg(target_os = "macos")]
use std::process::Child;
use std::process::{Command, Stdio};

use super::tls::{certificates, tls_listener};
use super::*;

fn tool(name: &str) -> Command {
    let bin = std::env::var_os("VIEWER_NET_DCMTK_BIN").expect("VIEWER_NET_DCMTK_BIN is not set");
    Command::new(Path::new(&bin).join(name))
}

/// Run a tool and show what it says.
fn run(name: &str, args: &[&str]) -> String {
    let output = tool(name).args(args).output().unwrap();
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text += &String::from_utf8_lossy(&output.stderr);
    println!("---- {name}: {}\n{text}", output.status);
    assert!(output.status.success(), "{name}");
    text
}

fn show(what: &str, side: &Side) {
    println!("---- activity log of our side, {what}");
    for a in side.service.activity(100).unwrap() {
        println!("{:?} {:?} {:?} {:?}", a.kind, a.result, a.counts, a.reason);
    }
}

#[test]
#[ignore = "needs DCMTK"]
fn dcmtk_sends_to_our_listener() {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let port = side.listen("OURS").to_string();
    run("echoscu", &["-v", "-aec", "OURS", "127.0.0.1", &port]);
    let mut damaged = slice(1, 1, 9);
    damaged.remove_element(tags::ROWS);
    let paths = [
        write(dir.path(), "1", &slice(1, 1, 1), EXPLICIT),
        write(dir.path(), "2", &slice(1, 1, 2), IMPLICIT),
        write(dir.path(), "3", &report(1, 2, 1), EXPLICIT),
        write(dir.path(), "4", &damaged, EXPLICIT),
        write(dir.path(), "5", &slice(1, 1, 5), EXPLICIT),
    ];
    let mut args = vec!["-v", "-R", "-nh", "-aec", "OURS", "127.0.0.1", &port];
    args.extend(paths.iter().map(|p| p.to_str().unwrap()));
    let text = run("storescu", &args);
    // The damaged one gets an answer, and the association goes on.
    assert_eq!(text.matches("(Success)").count(), 4, "{text}");
    assert_eq!(side.image_count(), 4);
    assert_eq!(side.library.quarantined().unwrap().len(), 1);
    for file in side.library.study_files(side.studies()[0].id).unwrap() {
        run(
            "dcmdump",
            &["-q", "+P", "0008,0018", file.path.to_str().unwrap()],
        );
    }
    show("receiving", &side);
}

/// The DCMTK of Slicer is built without TLS, so `openssl s_client` encrypts
/// for it. Both the DICOM and the TLS side are then not ours.
#[test]
#[ignore = "needs DCMTK"]
fn dcmtk_sends_over_tls() {
    let (side, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let (ca, identity) = certificates(dir.path());
    let to = tls_listener(&side, identity, None);
    let relay = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = relay.local_addr().unwrap().port().to_string();
    let thread = std::thread::spawn(move || {
        let (stream, _) = relay.accept().unwrap();
        let stream = std::os::fd::OwnedFd::from(stream);
        Command::new("/usr/bin/openssl")
            .args(["s_client", "-quiet", "-verify_return_error", "-CAfile"])
            .arg(ca)
            .args(["-connect", &format!("127.0.0.1:{to}")])
            .stdin(Stdio::from(stream.try_clone().unwrap()))
            .stdout(Stdio::from(stream))
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    });
    let paths = write_study(dir.path(), 1, 3);
    let mut args = vec!["-v", "-aec", "OURS", "127.0.0.1", &port];
    args.extend(paths.iter().map(|p| p.to_str().unwrap()));
    run("storescu", &args);
    let mut tunnel = thread.join().unwrap();
    let _ = tunnel.kill();
    let output = tunnel.wait_with_output().unwrap();
    println!("---- openssl s_client");
    let text = String::from_utf8_lossy(&output.stderr);
    println!("{text}");
    assert!(text.contains("verify return:1") && !text.contains("verify error"));
    assert_eq!(side.image_count(), 3);
    show("receiving over TLS", &side);
}

/// `dcmqrscp` with one storage area.
#[cfg(target_os = "macos")]
struct Archive {
    port: u16,
    child: Child,
    dir: TempDir,
}

#[cfg(target_os = "macos")]
impl Archive {
    /// `ours` is where it finds our listener for C-MOVE.
    fn start(ours: u16) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let port = free_port();
        let config = dir.path().join("dcmqrscp.cfg");
        let area = dir.path().join("area");
        std::fs::create_dir(&area).unwrap();
        let text = format!(
            "NetworkTCPPort = {port}\nMaxPDUSize = 16384\nMaxAssociations = 8\n\
             HostTable BEGIN\nours = (OURS, 127.0.0.1, {ours})\nHostTable END\n\
             VendorTable BEGIN\nVendorTable END\n\
             AETable BEGIN\nARCHIVE {} RW (10, 1024mb) ANY\nAETable END\n",
            area.display(),
        );
        std::fs::write(&config, text).unwrap();
        // dcmqrscp listens on all interfaces; the sandbox refuses anything
        // but loopback, in both directions.
        let profile = "(version 1)(allow default)(deny network*)\
            (allow network-bind)\
            (allow network-inbound (local ip \"localhost:*\"))\
            (allow network-outbound (remote ip \"localhost:*\"))\
            (allow network-outbound (remote unix-socket))";
        let bin = tool("dcmqrscp").get_program().to_owned();
        let log = std::fs::File::create(dir.path().join("log")).unwrap();
        let child = Command::new("/usr/bin/sandbox-exec")
            .args(["-p", profile])
            .arg(bin)
            .args(["-v", "-s", "-dhl", "-c"])
            .arg(&config)
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log))
            .spawn()
            .unwrap();
        Self { port, child, dir }
    }
}

#[cfg(target_os = "macos")]
impl Drop for Archive {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let log = std::fs::read(self.dir.path().join("log")).unwrap_or_default();
        println!("---- dcmqrscp\n{}", String::from_utf8_lossy(&log));
    }
}

/// Our side with a node for `dcmqrscp` which has study 1 (three slices and a
/// report) and study 2 (two slices), both sent there by our queue.
#[cfg(target_os = "macos")]
fn with_archive() -> (Side, NodeId, Archive) {
    let (ours, dir) = (Side::new(), tempfile::tempdir().unwrap());
    let archive = Archive::start(ours.listen("OURS"));
    let node = ours.node("archive", archive.port, "ARCHIVE");
    let config = ours.service.nodes().unwrap()[0].config.clone();
    wait_for("dcmqrscp", || {
        ours.service.test_node(&config).unwrap().recv().unwrap() == Ok(())
    });
    let mut one = write_study(dir.path(), 1, 3);
    one.push(write(dir.path(), "sr", &report(1, 2, 1), IMPLICIT));
    for paths in [one, write_study(dir.path(), 2, 2)] {
        let study = ours.import(&paths);
        let job = ours.service.send_study(study, node, Schedule::Now).unwrap();
        let done = ours.finished(job);
        assert!(done.counts.is_complete(), "{done:?}");
    }
    show("sending", &ours);
    (ours, node, archive)
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "needs DCMTK"]
fn send_and_query_dcmtk() {
    let (side, node, _archive) = with_archive();
    let find = |search: StudySearch| {
        let job = side.service.query(&[node], &search).unwrap();
        let (mut rows, mut end) = (Vec::new(), None);
        for event in &job.events {
            match event {
                QueryEvent::Study(_, row) => rows.push(*row),
                QueryEvent::NodeDone { end: e, .. } => end = Some(e),
                QueryEvent::Series(..) => {}
            }
        }
        rows.sort_by(|a, b| a.patient_id.cmp(&b.patient_id));
        println!("---- our query: {} rows, {end:?}", rows.len());
        assert_eq!(end, Some(QueryEnd::Complete));
        rows
    };
    let all = find(StudySearch::default());
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].study_instance_uid, study_uid(1));
    assert_eq!(all[0].patient_name, "Test^Patient1");
    assert_eq!(all[0].local.map(|l| l.images), Some(4));
    let search = |change: fn(&mut StudySearch)| {
        let mut s = StudySearch::default();
        change(&mut s);
        find(s).len()
    };
    assert_eq!(search(|s| s.patient_name = "Test Patient2".into()), 1);
    assert_eq!(search(|s| s.patient_id = "ID1".into()), 1);
    assert_eq!(search(|s| s.patient_id = "NOBODY".into()), 0);
    let day = |s: &mut StudySearch, d: &str| {
        s.date_from = Some(d.into());
        s.date_to = Some(d.into());
    };
    let mut on_day = StudySearch::default();
    day(&mut on_day, "20240115");
    assert_eq!(find(on_day.clone()).len(), 2);
    day(&mut on_day, "20240116");
    assert_eq!(find(on_day).len(), 0);
    let series = side
        .service
        .query_series(node, &study_uid(1), None)
        .unwrap();
    let rows = series
        .events
        .iter()
        .filter(|e| matches!(e, QueryEvent::Series(..)));
    assert_eq!(rows.count(), 2);
    show("query", &side);
}

/// Without options dcmqrscp takes uncompressed objects only. The images come
/// back with C-GET and are compared with the originals.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "needs DCMTK"]
fn send_compressed_to_dcmtk() {
    use super::transcode::{RLE, pixels, rle_slice};
    let (side, node, archive) = with_archive();
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (1..=3)
        .map(|n| write(dir.path(), &n.to_string(), &rle_slice(5, n), RLE))
        .collect();
    let study = side.import(&paths);
    let job = side.service.send_study(study, node, Schedule::Now).unwrap();
    assert!(side.finished(job).counts.is_complete());
    side.library.delete_studies(&[study]).unwrap();
    let request = RetrieveRequest {
        study_instance_uid: study_uid(5),
        series_instance_uid: None,
        expected: Some(3),
        patient: None,
    };
    let report = side
        .service
        .retrieve(node, &request)
        .unwrap()
        .wait()
        .unwrap();
    println!("---- back with C-GET: {report:?}");
    assert_eq!(report.end, RetrieveEnd::Complete);
    let study = side.studies().into_iter().find(|s| s.patient_id == "ID5");
    let files = side.library.study_files(study.unwrap().id).unwrap();
    assert_eq!(files.len(), 3);
    for file in files {
        run(
            "dcmdump",
            &["-q", "+P", "0028,0004", file.path.to_str().unwrap()],
        );
        assert_eq!(file.transfer_syntax_uid, EXPLICIT);
        let object = dicom_object::open_file(&file.path).unwrap();
        let n = crate::values::text(&object, tags::INSTANCE_NUMBER);
        assert_eq!(pixels(&object), pixels(&slice(5, 1, n.parse().unwrap())));
    }
    show("compressed images", &side);
    drop(archive);
}

#[cfg(target_os = "macos")]
fn retrieve(method: RetrieveMethod) {
    let (side, node, _archive) = with_archive();
    let mut config = side.service.nodes().unwrap()[0].config.clone();
    config.retrieve = method;
    side.service.update_node(node, &config).unwrap();
    let studies: Vec<_> = side.studies().iter().map(|s| s.id).collect();
    side.library.delete_studies(&studies).unwrap();
    assert_eq!(side.image_count(), 0);

    let fetch = |study, series: Option<String>, expected| {
        let request = RetrieveRequest {
            study_instance_uid: study_uid(study),
            series_instance_uid: series,
            expected: Some(expected),
            patient: None,
        };
        let report = side.service.retrieve(node, &request).unwrap().wait();
        println!("---- our {method:?}: {report:?}");
        report.unwrap()
    };
    let report = fetch(1, None, 4);
    assert_eq!(report.end, RetrieveEnd::Complete);
    assert_eq!(report.counts.received, 4);
    assert_eq!(
        fetch(2, Some(series_uid(2, 1)), 2).end,
        RetrieveEnd::Complete
    );
    assert_eq!(side.image_count(), 6);
    let nothing = fetch(3, None, 1).end;
    assert_ne!(nothing, RetrieveEnd::Complete);
    show("retrieving", &side);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "needs DCMTK"]
fn get_from_dcmtk() {
    retrieve(RetrieveMethod::Get);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "needs DCMTK"]
fn move_from_dcmtk() {
    retrieve(RetrieveMethod::Move);
}
