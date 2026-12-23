//! Interoperability with DCMTK command line tools, on loopback only.
//!
//! Ignored by default because the tools are not part of this repository. Run
//! with `VIEWER_NET_DCMTK_BIN=<directory> cargo test --test dcmtk -- --ignored`,
//! where the directory has echoscu, storescu, storescp, dcmqrscp and dcmdump.
//! The dcmqrscp test needs macOS, where the tool is confined to loopback.
#![cfg(unix)]

mod common;

use common::*;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::{Child, Command};
use viewer_net::*;

fn tool(name: &str) -> PathBuf {
    let bin = std::env::var_os("VIEWER_NET_DCMTK_BIN").expect("VIEWER_NET_DCMTK_BIN is not set");
    Path::new(&bin).join(name)
}

async fn run(name: &str, args: &[&str]) {
    let output = Command::new(tool(name)).args(args).output().await.unwrap();
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{name}: {text}");
}

#[tokio::test]
#[ignore = "needs DCMTK"]
async fn echoscu_and_storescu_to_our_scp() {
    let source = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let recorder = Recorder::new();
    let server = ScpServer::bind(scp_config(dir.path()), recorder.clone())
        .await
        .unwrap();
    let port = server.local_addr().port().to_string();
    run("echoscu", &["-aec", "TEST-SCP", "127.0.0.1", &port]).await;

    let explicit = write_file(source.path(), CT, 1, ELE, 512);
    let implicit = write_file(source.path(), CT, 2, ILE, 64);
    let jpeg = write_file(source.path(), SC, 3, JPEG, 64);
    let args = ["-R", "127.0.0.1", &port];
    let (explicit_s, implicit_s) = (explicit.to_str().unwrap(), implicit.to_str().unwrap());
    run("storescu", &[&args[..], &[explicit_s, implicit_s]].concat()).await;
    let args = ["-R", "-xy", "127.0.0.1", &port];
    run("storescu", &[&args[..], &[jpeg.to_str().unwrap()]].concat()).await;

    assert_eq!(recorder.count(), 3);
    // storescu may re-encode, so the objects are compared, not the bytes.
    for (n, original) in [(1, &explicit), (2, &implicit), (3, &jpeg)] {
        let stored = recorder.path_of(n);
        run("dcmdump", &["-q", stored.to_str().unwrap()]).await;
        assert_same(&open(&stored), &open(original));
    }
    server.shutdown().await;
}

/// `storescp` serving a single association on a loopback socket which it
/// inherits, so that it never listens itself.
async fn storescp(output: &Path) -> (SocketAddr, tokio::task::JoinHandle<Child>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let output = output.to_owned();
    let task = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let stream = stream.into_std().unwrap();
        stream.set_nonblocking(false).unwrap();
        Command::new(tool("storescp"))
            .args(["--inetd", "-dhl", "+xa", "+B", "-od"])
            .arg(output)
            .stdin(Stdio::from(std::os::fd::OwnedFd::from(stream)))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap()
    });
    (addr, task)
}

#[tokio::test]
#[ignore = "needs DCMTK"]
async fn our_scu_to_storescp() {
    let source = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (addr, task) = storescp(dir.path()).await;
    assert_eq!(client(addr).echo(&token()).await.unwrap(), Status::SUCCESS);
    drop(task.await.unwrap());

    let (addr, task) = storescp(dir.path()).await;
    let paths = [
        write_file(source.path(), CT, 1, ELE, 512),
        write_file(source.path(), CT, 2, ILE, 64),
        write_file(source.path(), SC, 3, JPEG, 64),
    ];
    let report = client(addr)
        .store(&paths, None, |_| {}, &token())
        .await
        .unwrap();
    assert!(report.is_complete(), "{report:?}");
    task.await.unwrap().wait().await.unwrap();
    let stored = files(dir.path());
    assert_eq!(stored.len(), 3);
    for (n, original) in (1..).zip(&paths) {
        let name = instance_uid(n);
        let copy = stored
            .iter()
            .find(|p| p.to_str().unwrap().ends_with(&name))
            .unwrap();
        assert_eq!(dataset_bytes(copy), dataset_bytes(original));
    }
}

/// A free port, for tools which cannot choose one themselves.
fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

#[cfg(target_os = "macos")]
#[tokio::test]
#[ignore = "needs DCMTK"]
async fn query_and_retrieve_from_dcmqrscp() {
    let source = tempfile::tempdir().unwrap();
    let archive = tempfile::tempdir().unwrap();
    let moved = tempfile::tempdir().unwrap();
    let got = tempfile::tempdir().unwrap();
    let moved_to = Recorder::new();
    let mut config = scp_config(moved.path());
    config.ae_title = "TEST-SCU".into();
    let destination = ScpServer::bind(config, moved_to.clone()).await.unwrap();

    let port = free_port();
    let config = archive.path().join("dcmqrscp.cfg");
    std::fs::write(
        &config,
        format!(
            "NetworkTCPPort = {port}\nMaxPDUSize = 16384\nMaxAssociations = 4\n\
             HostTable BEGIN\ntest = (TEST-SCU, 127.0.0.1, {})\nHostTable END\n\
             VendorTable BEGIN\nVendorTable END\n\
             AETable BEGIN\nTEST-SCP {} RW (10, 1024mb) ANY\nAETable END\n",
            destination.local_addr().port(),
            archive.path().display(),
        ),
    )
    .unwrap();
    // dcmqrscp listens on all interfaces; the sandbox refuses anything but
    // loopback, in both directions.
    let profile = "(version 1)(allow default)(deny network*)\
        (allow network-bind)\
        (allow network-inbound (local ip \"localhost:*\"))\
        (allow network-outbound (remote ip \"localhost:*\"))\
        (allow network-outbound (remote unix-socket))";
    let _archive = Command::new("/usr/bin/sandbox-exec")
        .args(["-p", profile])
        .arg(tool("dcmqrscp"))
        .args(["-s", "-dhl", "-c"])
        .arg(&config)
        .stderr(Stdio::null())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let client = client(([127, 0, 0, 1], port).into());
    let mut echo = client.echo(&token()).await;
    for _ in 0..100 {
        if echo.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        echo = client.echo(&token()).await;
    }
    echo.unwrap();

    let paths = [
        write_file(source.path(), CT, 1, ELE, 256),
        write_file(source.path(), CT, 2, ELE, 64),
    ];
    let report = client.store(&paths, None, |_| {}, &token()).await.unwrap();
    assert!(report.is_complete(), "{report:?}");

    let (study_uid, series_uid) = (instance_uid(900_001), instance_uid(900_002));
    for (query, expected) in [
        (Query::studies(), 1),
        (Query::series(&study_uid), 1),
        (Query::images(&study_uid, &series_uid), 2),
        (
            Query::studies().matching(dicom_dictionary_std::tags::PATIENT_ID, "NOBODY"),
            0,
        ),
    ] {
        let outcome = client.find(&query, &token()).await.unwrap();
        assert_eq!(outcome.status, Status::SUCCESS);
        assert_eq!(outcome.matches.len(), expected, "{query:?}");
    }

    let target = RetrieveTarget::Study { study_uid };
    let outcome = client
        .move_to(&target, "TEST-SCU", |_| {}, &token())
        .await
        .unwrap();
    assert_eq!(outcome.status, Status::SUCCESS, "{outcome:?}");
    assert_eq!(moved_to.count(), 2);

    let got_here = Recorder::new();
    let outcome = client
        .get(
            &target,
            &GetOptions::default(),
            StorageConfig::new(got.path()),
            got_here.clone(),
            |_| {},
            &token(),
        )
        .await
        .unwrap();
    assert_eq!(outcome.status, Status::SUCCESS, "{outcome:?}");
    assert_eq!(got_here.count(), 2);
    for n in 1..=2 {
        assert_same(&open(&got_here.path_of(n)), &open(&paths[n as usize - 1]));
        assert_same(&open(&moved_to.path_of(n)), &open(&paths[n as usize - 1]));
    }
    destination.shutdown().await;
}
