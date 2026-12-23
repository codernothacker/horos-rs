//! Verification and Storage between this library's client and server, and
//! misbehaving clients, on loopback.

mod common;

use common::*;
use dicom_ul::pdu::PDataValueType;
use dicom_ul::{ClientAssociationOptions, Pdu};
use std::io::{Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::task::spawn_blocking;
use viewer_net::*;

#[tokio::test]
async fn echo() {
    let dir = tempfile::tempdir().unwrap();
    let server = ScpServer::bind(scp_config(dir.path()), Recorder::new())
        .await
        .unwrap();
    assert!(server.local_addr().ip().is_loopback());
    let client = client(server.local_addr());
    assert_eq!(client.echo(&token()).await.unwrap(), Status::SUCCESS);
    server.shutdown().await;
    let e = client.echo(&token()).await.unwrap_err();
    assert!(matches!(e, Error::Connect(_)), "{e:?}");
}

#[test]
fn default_bind_address_is_loopback() {
    let config = ScpConfig::new("X", StorageConfig::new("unused"));
    assert!(config.bind.ip().is_loopback());
}

#[tokio::test]
async fn store_round_trip() {
    let source = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let recorder = Recorder::new();
    let server = ScpServer::bind(scp_config(dir.path()), recorder.clone())
        .await
        .unwrap();
    let plan = [
        (CT, 1, ELE, 256),
        (CT, 2, ELE, 512),
        (CT, 3, ILE, 64),
        (SC, 4, JPEG, 128),
        (CT, 5, uid::EXPLICIT_VR_BE, 32),
        (SC, 6, ELE, 1),
    ];
    let mut paths: Vec<_> = plan
        .iter()
        .map(|&(class, n, ts, side)| match ts {
            uid::EXPLICIT_VR_BE => {
                let path = source.path().join("big-endian");
                dataset(class, n, ELE, side)
                    .with_meta(dicom_object::meta::FileMetaTableBuilder::new().transfer_syntax(ts))
                    .unwrap()
                    .write_to_file(&path)
                    .unwrap();
                path
            }
            _ => write_file(source.path(), class, n, ts, side),
        })
        .collect();
    let junk = source.path().join("junk");
    std::fs::write(&junk, b"this is not DICOM").unwrap();
    paths.push(junk);

    let mut seen = 0;
    let report = client(server.local_addr())
        .store(&paths, None, |_| seen += 1, &token())
        .await
        .unwrap();
    assert_eq!(seen, paths.len());
    assert!(report.interrupted.is_none());
    assert_eq!(report.accepted(), plan.len());
    assert!(!report.is_complete());
    assert_eq!(report.items[6].outcome, StoreOutcome::Unreadable);
    for ((_, n, ts, _), item) in plan.iter().zip(&report.items) {
        assert_eq!(
            item.outcome,
            StoreOutcome::Answered {
                status: Status::SUCCESS,
                transfer_syntax: (*ts).into()
            }
        );
        let stored = recorder.path_of(*n);
        // The encoded data set is identical, and so are the parsed objects.
        assert_eq!(dataset_bytes(&stored), dataset_bytes(&item.path));
        let (a, b) = (open(&stored), open(&item.path));
        assert_same(&a, &b);
        assert_eq!(uid_of(a.meta().transfer_syntax()), *ts);
        assert_eq!(
            uid_of(a.meta().media_storage_sop_instance_uid()),
            instance_uid(*n)
        );
        assert_eq!(a.meta().source_application_entity_title(), Some("TEST-SCU"));
        assert!(!stored.to_str().unwrap().contains(&instance_uid(*n)));
    }
    assert_eq!(files(dir.path()).len(), plan.len());
    server.shutdown().await;
}

fn uid_of(s: &str) -> &str {
    s.trim_end_matches('\0')
}

#[tokio::test]
async fn small_pdus_and_large_batches() {
    let source = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let recorder = Recorder::new();
    let mut config = scp_config(dir.path());
    config.max_pdu = 0; // Clamped to the minimum.
    config.extra_sop_classes = (0..100).map(|i| format!("1.2.3.{i}")).collect();
    let server = ScpServer::bind(config, recorder.clone()).await.unwrap();
    // 100 classes with two contexts each need two associations.
    let paths: Vec<_> = (0..100)
        .map(|i| write_file(source.path(), &format!("1.2.3.{i}"), i, ELE, 60))
        .collect();
    let report = client(server.local_addr())
        .store(&paths, None, |_| {}, &token())
        .await
        .unwrap();
    assert!(report.is_complete(), "{report:?}");
    assert_eq!(recorder.count(), 100);
    assert_eq!(
        dataset_bytes(&recorder.path_of(77)),
        dataset_bytes(&paths[77])
    );
    server.shutdown().await;
}

/// The operations can run as tasks of a multi-threaded runtime.
#[test]
fn operations_can_move_between_threads() {
    fn is_send(_: impl Send) {}
    let client = client("127.0.0.1:1".parse().unwrap());
    let (dir, cancel) = (std::path::Path::new("unused"), token());
    let target = RetrieveTarget::Study {
        study_uid: "1.2".into(),
    };
    let options = GetOptions::default();
    let storage = StorageConfig::new(dir);
    is_send(client.echo(&cancel));
    is_send(client.store(&[], Some(Arc::new(FakeDecoder)), |_| {}, &cancel));
    is_send(client.find(&Query::studies(), &cancel));
    is_send(client.move_to(&target, "DEST", |_| {}, &cancel));
    let recorder = Recorder::new();
    is_send(client.get(&target, &options, storage, recorder, |_| {}, &cancel));
    // As a task that owns everything.
    is_send(async move { client.store(&[], None, |_| {}, &token()).await });
}

struct FakeDecoder;

impl Transcoder for FakeDecoder {
    fn transcode(&self, r: &TranscodeRequest) -> Result<Vec<u8>, TranscodeError> {
        assert_eq!(r.from_transfer_syntax, JPEG);
        assert_eq!(r.to_transfer_syntax, ILE);
        let object = dataset(SC, 2, ILE, 16);
        let mut out = Vec::new();
        let ts = dicom_transfer_syntax_registry::entries::IMPLICIT_VR_LITTLE_ENDIAN.erased();
        object
            .write_dataset_with_ts(&mut out, &ts)
            .map_err(|_| TranscodeError)?;
        Ok(out)
    }
}

#[tokio::test]
async fn falls_back_to_uncompressed() {
    let source = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let recorder = Recorder::new();
    let mut config = scp_config(dir.path());
    config.transfer_syntaxes = vec![ILE.into()];
    let server = ScpServer::bind(config, recorder.clone()).await.unwrap();
    let paths = [
        write_file(source.path(), CT, 1, ELE, 16),
        write_file(source.path(), SC, 2, JPEG, 16),
        write_file(source.path(), "1.2.3.4", 3, ELE, 16),
    ];
    let client = client(server.local_addr());
    let answered = StoreOutcome::Answered {
        status: Status::SUCCESS,
        transfer_syntax: ILE.into(),
    };
    let report = client.store(&paths, None, |_| {}, &token()).await.unwrap();
    let outcomes: Vec<_> = report.items.into_iter().map(|i| i.outcome).collect();
    assert_eq!(
        outcomes,
        [
            answered.clone(),
            StoreOutcome::NeedsTranscoding,
            StoreOutcome::NotAccepted
        ]
    );
    let stored = open(&recorder.path_of(1));
    let original = open(&paths[0]);
    assert_same(&stored, &original);

    let report = client
        .store(&paths[1..2], Some(Arc::new(FakeDecoder)), |_| {}, &token())
        .await
        .unwrap();
    assert_eq!(report.items[0].outcome, answered);
    assert_eq!(recorder.count(), 2);
    server.shutdown().await;
}

/// Start a C-STORE, send some of the data and return when it is on disk.
async fn start_transfer(server: &ScpServer, dir: &std::path::Path) -> RawClient {
    let addr = server.local_addr();
    let raw = spawn_blocking(move || {
        let mut raw = raw_client(addr, CT);
        let request = store_request(CT, &instance_uid(1));
        raw.send(&pdv(1, PDataValueType::Command, request, true))
            .unwrap();
        for _ in 0..20 {
            raw.send(&pdv(1, PDataValueType::Data, vec![0; 32_000], false))
                .unwrap();
        }
        raw
    })
    .await
    .unwrap();
    wait_until("the partial file has data", || {
        files(dir)
            .first()
            .is_some_and(|f| f.metadata().unwrap().len() > 100_000)
    })
    .await;
    assert_eq!(files(dir)[0].extension().unwrap(), "part");
    raw
}

#[tokio::test]
async fn abort_leaves_no_partial_file() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = Recorder::new();
    let server = ScpServer::bind(scp_config(dir.path()), recorder.clone())
        .await
        .unwrap();
    let raw = start_transfer(&server, dir.path()).await;
    raw.abort().unwrap();
    wait_until("the file is gone", || files(dir.path()).is_empty()).await;
    // The same when the connection just breaks.
    let raw = start_transfer(&server, dir.path()).await;
    drop(raw);
    wait_until("the file is gone", || files(dir.path()).is_empty()).await;
    assert_eq!(recorder.count(), 0);
    server.shutdown().await;
}

#[tokio::test]
async fn shutdown_ends_transfers_and_idle_associations() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = scp_config(dir.path());
    config.shutdown_grace = Duration::from_millis(200);
    let server = ScpServer::bind(config, Recorder::new()).await.unwrap();
    let addr = server.local_addr();
    let mut transfer = start_transfer(&server, dir.path()).await;
    let mut idle = spawn_blocking(move || raw_client(addr, CT)).await.unwrap();
    let start = Instant::now();
    server.shutdown().await;
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(files(dir.path()).is_empty());
    spawn_blocking(move || {
        assert!(matches!(idle.receive(), Ok(Pdu::AbortRQ { .. })));
        assert!(matches!(transfer.receive(), Ok(Pdu::AbortRQ { .. })));
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn shutdown_lets_an_object_finish() {
    let dir = tempfile::tempdir().unwrap();
    let recorder = Recorder::new();
    let server = ScpServer::bind(scp_config(dir.path()), recorder.clone())
        .await
        .unwrap();
    let addr = server.local_addr();
    let mut raw = spawn_blocking(move || raw_client(addr, CT)).await.unwrap();
    let mut data = Vec::new();
    let ts = dicom_transfer_syntax_registry::entries::EXPLICIT_VR_LITTLE_ENDIAN.erased();
    dataset(CT, 1, ELE, 64)
        .write_dataset_with_ts(&mut data, &ts)
        .unwrap();
    let rest = data.split_off(1000);
    let request = store_request(CT, &instance_uid(1));
    raw.send(&pdv(1, PDataValueType::Command, request, true))
        .unwrap();
    raw.send(&pdv(1, PDataValueType::Data, data, false))
        .unwrap();
    wait_until("the transfer has begun", || !files(dir.path()).is_empty()).await;
    let shutdown = tokio::spawn(server.shutdown());
    tokio::time::sleep(Duration::from_millis(100)).await;
    raw.send(&pdv(1, PDataValueType::Data, rest, true)).unwrap();
    shutdown.await.unwrap();
    assert_eq!(recorder.count(), 1);
    assert!(recorder.path_of(1).is_file());
}

#[tokio::test]
async fn ae_titles_are_checked() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = scp_config(dir.path());
    config.allowed_calling_aes = Some(vec!["SOMEONE-ELSE".into()]);
    let server = ScpServer::bind(config.clone(), Recorder::new())
        .await
        .unwrap();
    let e = client(server.local_addr())
        .echo(&token())
        .await
        .unwrap_err();
    assert!(
        matches!(e, Error::Rejected(Rejection::CallingAeNotRecognized)),
        "{e:?}"
    );
    server.shutdown().await;

    config.allowed_calling_aes = Some(vec!["TEST-SCU".into()]);
    config.require_called_ae = true;
    let server = ScpServer::bind(config, Recorder::new()).await.unwrap();
    let port = server.local_addr().port();
    client(server.local_addr()).echo(&token()).await.unwrap();
    let e = client_with(RemoteNode::new("127.0.0.1", port, "WRONG"))
        .echo(&token())
        .await
        .unwrap_err();
    assert!(
        matches!(e, Error::Rejected(Rejection::CalledAeNotRecognized)),
        "{e:?}"
    );
    server.shutdown().await;
}

#[tokio::test]
async fn associations_are_reported() {
    let source = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let recorder = Recorder::new();
    let mut config = scp_config(dir.path());
    config.allowed_calling_aes = Some(vec!["TEST-SCU".into(), "RAW-SCU".into()]);
    config.shutdown_grace = Duration::from_millis(100);
    let server = ScpServer::bind(config, recorder.clone()).await.unwrap();
    let addr = server.local_addr();

    let paths = [write_file(source.path(), CT, 1, ELE, 16)];
    let sent = client(addr).store(&paths, None, |_| {}, &token()).await;
    assert!(sent.unwrap().is_complete());
    let closed = |n| {
        let events = recorder.events.lock().unwrap();
        let closed = |e: &&AssociationEvent| !matches!(e.kind, AssociationEventKind::Opened);
        events.iter().filter(closed).count() == n
    };
    wait_until("the first is closed", || closed(1)).await;

    let remote = RemoteNode::new("127.0.0.1", addr.port(), "ANY");
    let stranger = DicomClient::new(ClientConfig::new("STRANGER"), remote);
    stranger.echo(&token()).await.unwrap_err();
    wait_until("the second is rejected", || closed(2)).await;

    let raw = spawn_blocking(move || raw_client(addr, CT)).await.unwrap();
    raw.abort().unwrap();
    wait_until("the third is closed", || closed(3)).await;
    let raw = spawn_blocking(move || raw_client(addr, CT)).await.unwrap();
    drop(raw);
    wait_until("the fourth is closed", || closed(4)).await;
    let _raw = spawn_blocking(move || raw_client(addr, CT)).await.unwrap();
    server.shutdown().await;

    let events = recorder.events.lock().unwrap();
    assert!(events.iter().all(|e| e.peer_address.ip() == addr.ip()));
    let object = &recorder.objects.lock().unwrap()[0].object;
    assert_eq!(object.peer_address, Some(events[0].peer_address));
    // Nothing of the object.
    let text = format!("{events:?}");
    assert!(!text.contains("SYNTH") && !text.contains(&instance_uid(1)));
    let seen: Vec<_> = events
        .iter()
        .map(|e| (e.association, e.calling_ae.as_str(), e.kind))
        .collect();
    use AssociationEventKind::{Closed, Opened, Rejected};
    let closed = |objects, end| Closed { objects, end };
    assert_eq!(
        seen,
        [
            (1, "TEST-SCU", Opened),
            (1, "TEST-SCU", closed(1, AssociationEnd::Released)),
            (2, "STRANGER", Rejected(Rejection::CallingAeNotRecognized)),
            (3, "RAW-SCU", Opened),
            (3, "RAW-SCU", closed(0, AssociationEnd::AbortedByPeer)),
            (4, "RAW-SCU", Opened),
            (4, "RAW-SCU", closed(0, AssociationEnd::ConnectionLost)),
            (5, "RAW-SCU", Opened),
            (5, "RAW-SCU", closed(0, AssociationEnd::Aborted)),
        ]
    );
}

#[tokio::test]
async fn associations_are_limited() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = scp_config(dir.path());
    config.max_associations = 1;
    let server = ScpServer::bind(config, Recorder::new()).await.unwrap();
    let addr = server.local_addr();
    let raw = spawn_blocking(move || raw_client(addr, CT)).await.unwrap();
    let e = client(addr).echo(&token()).await.unwrap_err();
    assert!(
        matches!(e, Error::Rejected(Rejection::LocalLimitExceeded)),
        "{e:?}"
    );
    spawn_blocking(move || raw.release().unwrap())
        .await
        .unwrap();
    // The slot is free again as soon as the server has closed the connection.
    let mut result = client(addr).echo(&token()).await;
    for _ in 0..50 {
        if result.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        result = client(addr).echo(&token()).await;
    }
    result.unwrap();
    server.shutdown().await;
}

#[tokio::test]
async fn oversized_dataset_is_aborted() {
    let source = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let recorder = Recorder::new();
    let mut config = scp_config(dir.path());
    config.storage.max_dataset_bytes = 100_000;
    let server = ScpServer::bind(config, recorder.clone()).await.unwrap();
    let paths = [
        write_file(source.path(), CT, 1, ELE, 100),
        write_file(source.path(), CT, 2, ELE, 1024),
        write_file(source.path(), CT, 3, ELE, 100),
    ];
    let report = client(server.local_addr())
        .store(&paths, None, |_| {}, &token())
        .await
        .unwrap();
    assert_eq!(report.accepted(), 1);
    assert!(
        matches!(
            report.interrupted,
            Some(Error::PeerAborted(_) | Error::ConnectionClosed)
        ),
        "{report:?}"
    );
    assert_eq!(report.items[1].outcome, StoreOutcome::NotCompleted);
    assert_eq!(report.items[2].outcome, StoreOutcome::NotCompleted);
    server.shutdown().await;
    assert_eq!(files(dir.path()).len(), 1);
}

#[tokio::test]
async fn hostile_uids_and_mismatched_data() {
    let parent = tempfile::tempdir().unwrap();
    let dir = parent.path().join("storage");
    let recorder = Recorder::new();
    let server = ScpServer::bind(scp_config(&dir), recorder.clone())
        .await
        .unwrap();
    let addr = server.local_addr();
    spawn_blocking(move || {
        let mut data = Vec::new();
        let ts = dicom_transfer_syntax_registry::entries::EXPLICIT_VR_LITTLE_ENDIAN.erased();
        dataset(CT, 1, ELE, 8)
            .write_dataset_with_ts(&mut data, &ts)
            .unwrap();
        let mut raw = raw_client(addr, CT);
        for bad in ["../../evil", "C:\\evil", "/tmp/evil", ""] {
            assert_eq!(raw_store(&mut raw, CT, bad, data.clone()), 0x0117);
        }
        // Another instance, another class, and no DICOM at all.
        assert_eq!(raw_store(&mut raw, CT, "1.2.3", data.clone()), 0xA900);
        assert_eq!(
            raw_store(&mut raw, SC, &instance_uid(1), data.clone()),
            0x0122
        );
        assert_eq!(raw_store(&mut raw, CT, "1.2.3", vec![b'x'; 500]), 0xC000);
        // The association is still usable.
        assert_eq!(raw_store(&mut raw, CT, &instance_uid(1), data), 0);
        raw.release().unwrap();
    })
    .await
    .unwrap();
    server.shutdown().await;
    assert_eq!(recorder.count(), 1);
    assert_eq!(files(parent.path()).len(), 1);
}

#[tokio::test]
async fn handler_decides_the_status() {
    let source = tempfile::tempdir().unwrap();
    let path = [write_file(source.path(), CT, 1, ELE, 16)];
    let new = Recorder::default;
    let cases = [
        (
            Recorder {
                begin: Err(Status::OUT_OF_RESOURCES),
                ..new()
            },
            Status::OUT_OF_RESOURCES,
            0,
        ),
        (
            Recorder {
                verdict: Verdict::Discard(Status::SUCCESS),
                ..new()
            },
            Status::SUCCESS,
            0,
        ),
        (
            Recorder {
                stored: Status::PROCESSING_FAILURE,
                ..new()
            },
            Status::PROCESSING_FAILURE,
            0,
        ),
        (
            Recorder {
                stored: Status::WARNING,
                ..new()
            },
            Status::WARNING,
            1,
        ),
    ];
    for (recorder, expected, left) in cases {
        let dir = tempfile::tempdir().unwrap();
        let server = ScpServer::bind(scp_config(dir.path()), recorder)
            .await
            .unwrap();
        let report = client(server.local_addr())
            .store(&path, None, |_| {}, &token())
            .await
            .unwrap();
        assert!(
            matches!(&report.items[0].outcome,
                StoreOutcome::Answered { status, .. } if *status == expected),
            "{report:?}"
        );
        server.shutdown().await;
        assert_eq!(files(dir.path()).len(), left);
    }
}

/// Takes the file away, and then says no.
struct Mover(std::path::PathBuf);

impl StoreHandler for Mover {
    async fn stored(&self, object: StoredObject) -> Status {
        if object.object.sop_instance_uid == instance_uid(1) {
            std::fs::rename(&object.path, &self.0).unwrap();
        } else {
            std::fs::remove_file(&object.path).unwrap();
        }
        Status::CANNOT_UNDERSTAND
    }
}

#[tokio::test]
async fn handler_may_take_the_file_and_refuse_it() {
    let source = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let paths = [
        write_file(source.path(), CT, 1, ELE, 16),
        write_file(source.path(), CT, 2, ELE, 16),
    ];
    let moved = source.path().join("moved");
    let server = ScpServer::bind(scp_config(dir.path()), Mover(moved.clone()))
        .await
        .unwrap();
    let report = client(server.local_addr())
        .store(&paths, None, |_| {}, &token())
        .await
        .unwrap();
    assert!(report.interrupted.is_none(), "{report:?}");
    for item in &report.items {
        assert!(matches!(
            item.outcome,
            StoreOutcome::Answered {
                status: Status::CANNOT_UNDERSTAND,
                ..
            }
        ));
    }
    server.shutdown().await;
    assert!(moved.is_file());
    assert!(files(dir.path()).is_empty());
}

#[tokio::test]
async fn storage_failure_is_reported() {
    let source = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let paths = [write_file(source.path(), CT, 1, ELE, 512)];
    let server = ScpServer::bind(scp_config(dir.path()), Recorder::new())
        .await
        .unwrap();
    std::fs::remove_dir(dir.path().join(".incoming")).unwrap();
    let report = client(server.local_addr())
        .store(&paths, None, |_| {}, &token())
        .await
        .unwrap();
    assert!(matches!(
        report.items[0].outcome,
        StoreOutcome::Answered {
            status: Status::OUT_OF_RESOURCES,
            ..
        }
    ));
    server.shutdown().await;
}

struct Stuck;

impl StoreHandler for Stuck {
    async fn stored(&self, _: StoredObject) -> Status {
        std::future::pending().await
    }
}

#[tokio::test]
async fn store_can_be_cancelled() {
    let source = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let paths = [
        write_file(source.path(), CT, 1, ELE, 16),
        write_file(source.path(), CT, 2, ELE, 16),
    ];
    let server = ScpServer::bind(scp_config(dir.path()), Stuck)
        .await
        .unwrap();
    let cancel = token();
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        trigger.cancel();
    });
    let start = Instant::now();
    let report = client(server.local_addr())
        .store(&paths, None, |_| {}, &cancel)
        .await
        .unwrap();
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(matches!(report.interrupted, Some(Error::Cancelled)));
    assert_eq!(report.items.len(), 2);
    assert_eq!(report.accepted(), 0);
    drop(server);
}

#[tokio::test]
async fn silent_peer_times_out_or_is_cancelled() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mut config = ClientConfig::new("TEST-SCU");
    config.timeouts.association = Duration::from_millis(200);
    let remote = RemoteNode::new("127.0.0.1", addr.port(), "SILENT");
    let e = DicomClient::new(config, remote)
        .echo(&token())
        .await
        .unwrap_err();
    assert!(
        matches!(e, Error::Timeout(TimeoutKind::Association)),
        "{e:?}"
    );
    let cancel = token();
    let echo = client(addr);
    let (result, ()) = tokio::join!(echo.echo(&cancel), async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        cancel.cancel();
    });
    assert!(matches!(result, Err(Error::Cancelled)));
}

#[tokio::test]
async fn malformed_connections_are_closed() {
    let dir = tempfile::tempdir().unwrap();
    let mut config = scp_config(dir.path());
    config.association_timeout = Duration::from_millis(500);
    let server = ScpServer::bind(config, Recorder::new()).await.unwrap();
    let addr = server.local_addr();
    spawn_blocking(move || {
        let inputs: [&[u8]; 5] = [
            b"GET / HTTP/1.1\r\n\r\n",
            // Association request which claims 4 GiB.
            &[1, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0, 1],
            // Too short, then truncated, then a release out of order.
            &[1, 0, 0, 0, 0, 2, 0, 1],
            &[1, 0, 0, 0, 1, 0, 0, 1],
            &[5, 0, 0, 0, 0, 4, 0, 0, 0, 0],
        ];
        for input in inputs {
            let start = Instant::now();
            let mut stream = std::net::TcpStream::connect(addr).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream.write_all(input).unwrap();
            let mut answer = Vec::new();
            let _ = stream.read_to_end(&mut answer);
            assert!(answer.is_empty() || answer[0] == 7, "{answer:?}");
            assert!(start.elapsed() < Duration::from_secs(4));
        }
        // A PDU over the announced limit.
        let mut raw = ClientAssociationOptions::new()
            .with_abstract_syntax(CT)
            .establish(addr)
            .unwrap();
        raw.inner_stream()
            .write_all(&[4, 0, 0, 0x20, 0, 0, 0, 0])
            .unwrap();
        assert!(matches!(raw.receive(), Ok(Pdu::AbortRQ { .. }) | Err(_)));
    })
    .await
    .unwrap();
    client(addr).echo(&token()).await.unwrap();
    server.shutdown().await;
}
