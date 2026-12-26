//! C-FIND, C-MOVE and C-GET against scripted peers built on `dicom-ul`.

mod common;

use common::*;
use dicom_core::{DataElement, VR};
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use dicom_transfer_syntax_registry::entries::EXPLICIT_VR_LITTLE_ENDIAN;
use dicom_ul::association::Association;
use dicom_ul::association::server::{AcceptAny, Negotiation};
use dicom_ul::pdu::{PDataValueType, RequestorRoles};
use dicom_ul::{Pdu, ServerAssociation, ServerAssociationOptions};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::ops::ControlFlow;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use viewer_net::*;

/// Grants the SCP role as requested, or not at all.
struct Roles(bool);

impl Negotiation for Roles {
    fn negotiate_roles(&self, _: &str, scu: bool, scp: bool) -> Option<RequestorRoles> {
        self.0.then_some(RequestorRoles { scu, scp })
    }
}

struct Peer {
    assoc: ServerAssociation<TcpStream>,
}

impl Peer {
    /// Serve one association with `script` on a thread.
    fn run(
        roles: bool,
        script: impl FnOnce(&mut Peer) + Send + 'static,
    ) -> (SocketAddr, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let thread = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let assoc = ServerAssociationOptions::new()
                .ae_access_control(AcceptAny)
                .with_negotiation(Roles(roles))
                .promiscuous(true)
                .read_timeout(Duration::from_secs(10))
                .establish(stream)
                .unwrap();
            script(&mut Peer { assoc });
        });
        (addr, thread)
    }

    /// Receive a command, or a data set.
    fn receive(&mut self) -> (u8, InMemDicomObject) {
        let (context, object, _) = self.receive_all();
        (context, object)
    }

    /// With the bytes that it was made of.
    fn receive_all(&mut self) -> (u8, InMemDicomObject, Vec<u8>) {
        let mut bytes = Vec::new();
        loop {
            let Pdu::PData { data } = self.assoc.receive().unwrap() else {
                panic!("expected P-DATA");
            };
            for pdv in data {
                bytes.extend(pdv.data);
                if pdv.is_last {
                    let object = match pdv.value_type {
                        PDataValueType::Command => parse_command(&bytes),
                        PDataValueType::Data => InMemDicomObject::read_dataset_with_ts(
                            bytes.as_slice(),
                            &EXPLICIT_VR_LITTLE_ENDIAN.erased(),
                        )
                        .unwrap(),
                    };
                    return (pdv.presentation_context_id, object, bytes);
                }
            }
        }
    }

    fn send_data(&mut self, context: u8, object: &InMemDicomObject) {
        let mut data = Vec::new();
        object
            .write_dataset_with_ts(&mut data, &EXPLICIT_VR_LITTLE_ENDIAN.erased())
            .unwrap();
        self.assoc
            .send(&pdv(context, PDataValueType::Data, data, true))
            .unwrap();
    }

    fn respond(&mut self, context: u8, request: u16, status: u16, counts: [u16; 4], data: bool) {
        let [remaining, completed, failed, warning] = counts;
        let rsp = command(
            &[],
            &[
                (tags::COMMAND_FIELD, request | 0x8000),
                (tags::MESSAGE_ID_BEING_RESPONDED_TO, 1),
                (tags::COMMAND_DATA_SET_TYPE, if data { 1 } else { 0x0101 }),
                (tags::STATUS, status),
                (tags::NUMBER_OF_REMAINING_SUBOPERATIONS, remaining),
                (tags::NUMBER_OF_COMPLETED_SUBOPERATIONS, completed),
                (tags::NUMBER_OF_FAILED_SUBOPERATIONS, failed),
                (tags::NUMBER_OF_WARNING_SUBOPERATIONS, warning),
            ],
        );
        self.assoc
            .send(&pdv(context, PDataValueType::Command, rsp, true))
            .unwrap();
    }

    fn expect_release(&mut self) {
        assert_eq!(self.assoc.receive().unwrap(), Pdu::ReleaseRQ);
        self.assoc.send(&Pdu::ReleaseRP).unwrap();
    }
}

fn text(object: &InMemDicomObject, tag: dicom_core::Tag) -> String {
    let value = object.element(tag).unwrap().to_str().unwrap();
    value.trim_end_matches(['\0', ' ']).to_owned()
}

fn study(n: u32) -> InMemDicomObject {
    InMemDicomObject::from_element_iter([
        DataElement::new(tags::SPECIFIC_CHARACTER_SET, VR::CS, "ISO_IR 192"),
        DataElement::new(tags::PATIENT_NAME, VR::PN, "Synthétique^Test"),
        DataElement::new(tags::STUDY_INSTANCE_UID, VR::UI, instance_uid(n)),
    ])
}

const FIND: u16 = 0x0020;
const MOVE: u16 = 0x0021;
const GET: u16 = 0x0010;

#[tokio::test]
async fn find_returns_matches() {
    let (addr, peer) = Peer::run(false, |peer| {
        let (context, rq) = peer.receive();
        assert_eq!(number(&rq, tags::COMMAND_FIELD), FIND);
        assert_eq!(
            text(&rq, tags::AFFECTED_SOP_CLASS_UID),
            uid::STUDY_ROOT_FIND
        );
        let (_, identifier) = peer.receive();
        assert_eq!(text(&identifier, tags::QUERY_RETRIEVE_LEVEL), "STUDY");
        assert_eq!(text(&identifier, tags::PATIENT_NAME), "SYNTHÉ*");
        assert_eq!(text(&identifier, tags::STUDY_DATE), "20200101-20201231");
        assert!(identifier.element(tags::MODALITIES_IN_STUDY).is_ok());
        for n in 0..3 {
            let status = if n == 1 { 0xFF01 } else { 0xFF00 };
            peer.respond(context, FIND, status, [0; 4], true);
            peer.send_data(context, &study(n));
        }
        peer.respond(context, FIND, 0, [0; 4], false);
        peer.expect_release();
    });
    let query = Query::studies()
        .matching(tags::PATIENT_NAME, "SYNTHÉ*")
        .matching(tags::STUDY_DATE, "20200101-20201231");
    assert!(!format!("{query:?}").contains("SYNTH"));
    let outcome = client(addr).find(&query, &token()).await.unwrap();
    assert_eq!(outcome.status, Status::SUCCESS);
    assert_eq!(outcome.matches.len(), 3);
    assert_eq!(
        text(&outcome.matches[2], tags::PATIENT_NAME),
        "Synthétique^Test"
    );
    peer.join().unwrap();
}

/// For nodes that do not know UTF-8, or do not say what they write.
#[tokio::test]
async fn find_in_the_character_set_of_the_node() {
    let has = |bytes: &[u8], part: &[u8]| bytes.windows(part.len()).any(|w| w == part);
    // Cyrillic, in ISO 8859-5.
    let coded = b"\xB8\xD2\xD0\xDD\xDE\xD2".as_slice();
    let (addr, peer) = Peer::run(false, move |peer| {
        let (context, _) = peer.receive();
        let (_, identifier, bytes) = peer.receive_all();
        assert_eq!(
            text(&identifier, tags::SPECIFIC_CHARACTER_SET),
            "ISO_IR 144"
        );
        assert!(has(&bytes, coded));
        peer.respond(context, FIND, 0xFF00, [0; 4], true);
        // Without a word about the character set.
        let mut data = vec![0x10, 0, 0x10, 0, b'P', b'N', coded.len() as u8, 0];
        data.extend(coded);
        let data = pdv(context, PDataValueType::Data, data, true);
        peer.assoc.send(&data).unwrap();
        // This one names another.
        peer.respond(context, FIND, 0xFF00, [0; 4], true);
        peer.send_data(context, &study(1));
        peer.respond(context, FIND, 0, [0; 4], false);
        peer.expect_release();
    });
    let config = |set: &str| {
        let mut config = ClientConfig::new("TEST-SCU");
        config.character_set = Some(set.into());
        config
    };
    let remote = RemoteNode::new("127.0.0.1", addr.port(), "PEER");
    let client = DicomClient::new(config("ISO_IR 144"), remote);
    let query = Query::studies().matching(tags::PATIENT_NAME, "Иванов");
    let found = client.find(&query, &token()).await.unwrap().matches;
    assert_eq!(text(&found[0], tags::PATIENT_NAME), "Иванов");
    assert_eq!(text(&found[1], tags::PATIENT_NAME), "Synthétique^Test");
    peer.join().unwrap();

    // Letters that the set does not have are asked for in UTF-8, plain ones as always.
    for (set, name, expected) in [
        ("ISO_IR 100", "Иванов", Some("ISO_IR 192")),
        ("NO SUCH SET", "Müller", Some("ISO_IR 192")),
        ("ISO_IR 100", "Muller", None),
    ] {
        let (addr, peer) = Peer::run(false, move |peer| {
            let (context, _) = peer.receive();
            let (_, identifier) = peer.receive();
            let named = identifier.get(tags::SPECIFIC_CHARACTER_SET);
            assert_eq!(named.map(|e| e.to_str().unwrap()).as_deref(), expected);
            peer.respond(context, FIND, 0, [0; 4], false);
            peer.expect_release();
        });
        let remote = RemoteNode::new("127.0.0.1", addr.port(), "PEER");
        let client = DicomClient::new(config(set), remote);
        let query = Query::studies().matching(tags::PATIENT_NAME, name);
        client.find(&query, &token()).await.unwrap();
        peer.join().unwrap();
    }
}

#[tokio::test]
async fn find_levels_need_their_parents() {
    let addr = "127.0.0.1:1".parse().unwrap();
    for query in [
        Query::new(QueryLevel::Series),
        Query::series("not a uid"),
        Query::images("1.2.3", ""),
    ] {
        let e = client(addr).find(&query, &token()).await.unwrap_err();
        assert!(matches!(e, Error::InvalidArgument(_)));
    }
}

#[tokio::test]
async fn find_is_cancelled_by_the_callback() {
    let (addr, peer) = Peer::run(false, |peer| {
        let (context, _) = peer.receive();
        peer.receive();
        for n in 0..2 {
            peer.respond(context, FIND, 0xFF00, [0; 4], true);
            peer.send_data(context, &study(n));
        }
        let (_, rq) = peer.receive();
        assert_eq!(number(&rq, tags::COMMAND_FIELD), 0x0FFF);
        assert_eq!(number(&rq, tags::MESSAGE_ID_BEING_RESPONDED_TO), 1);
        peer.respond(context, FIND, 0xFE00, [0; 4], false);
        peer.expect_release();
    });
    let mut seen = 0;
    let status = client(addr)
        .find_each(
            &Query::studies(),
            |_| {
                seen += 1;
                ControlFlow::Break(())
            },
            &token(),
        )
        .await
        .unwrap();
    assert_eq!(status, Status::CANCEL);
    assert_eq!(seen, 1);
    peer.join().unwrap();
}

#[tokio::test]
async fn unconfirmed_cancel_aborts() {
    let (addr, peer) = Peer::run(false, |peer| {
        peer.receive();
        peer.receive();
        let (_, rq) = peer.receive();
        assert_eq!(number(&rq, tags::COMMAND_FIELD), 0x0FFF);
        assert!(matches!(peer.assoc.receive(), Ok(Pdu::AbortRQ { .. })));
    });
    let cancel = token();
    let client = client(addr);
    let query = Query::studies();
    let start = Instant::now();
    let (result, ()) = tokio::join!(client.find(&query, &cancel), async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        cancel.cancel();
    });
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    assert!(start.elapsed() < Duration::from_secs(5));
    peer.join().unwrap();
}

#[tokio::test]
async fn a_query_without_an_end_is_left() {
    let (addr, peer) = Peer::run(false, |peer| {
        let (context, _) = peer.receive();
        peer.receive();
        for n in 0..1000 {
            peer.respond(context, FIND, 0xFF00, [0; 4], true);
            peer.send_data(context, &study(n % 3));
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    let mut config = ClientConfig::new("TEST-SCU");
    config.timeouts.query = Duration::from_millis(300);
    let client = DicomClient::new(config, RemoteNode::new("127.0.0.1", addr.port(), "PEER"));
    let start = Instant::now();
    let e = client.find(&Query::studies(), &token()).await.unwrap_err();
    assert!(matches!(e, Error::Timeout(TimeoutKind::Response)), "{e:?}");
    assert!(start.elapsed() < Duration::from_secs(5));
    drop(peer);
}

#[tokio::test]
async fn silent_peer_times_out() {
    let (addr, peer) = Peer::run(false, |peer| {
        peer.receive();
        peer.receive();
        assert!(matches!(peer.assoc.receive(), Ok(Pdu::AbortRQ { .. })));
    });
    let mut config = ClientConfig::new("TEST-SCU");
    config.timeouts.response = Duration::from_millis(200);
    let client = DicomClient::new(config, RemoteNode::new("127.0.0.1", addr.port(), "PEER"));
    let e = client.find(&Query::studies(), &token()).await.unwrap_err();
    assert!(matches!(e, Error::Timeout(TimeoutKind::Response)), "{e:?}");
    peer.join().unwrap();
}

#[tokio::test]
async fn move_reports_progress_and_failures() {
    let (addr, peer) = Peer::run(false, |peer| {
        let (context, rq) = peer.receive();
        assert_eq!(number(&rq, tags::COMMAND_FIELD), MOVE);
        assert_eq!(text(&rq, tags::MOVE_DESTINATION), "DEST");
        let (_, identifier) = peer.receive();
        assert_eq!(text(&identifier, tags::QUERY_RETRIEVE_LEVEL), "SERIES");
        peer.respond(context, MOVE, 0xFF00, [1, 1, 0, 0], false);
        peer.respond(context, MOVE, 0xB000, [0, 1, 1, 0], true);
        peer.send_data(
            context,
            &InMemDicomObject::from_element_iter([DataElement::new(
                tags::FAILED_SOP_INSTANCE_UID_LIST,
                VR::UI,
                "1.2.3",
            )]),
        );
        peer.expect_release();
    });
    let target = RetrieveTarget::Series {
        study_uid: "1.2".into(),
        series_uid: "1.2.3".into(),
    };
    let mut progress = Vec::new();
    let outcome = client(addr)
        .move_to(&target, "DEST", |p| progress.push(p), &token())
        .await
        .unwrap();
    assert_eq!(outcome.status, Status::WARNING);
    assert_eq!(outcome.failed_instances, ["1.2.3"]);
    assert_eq!(progress.len(), 2);
    assert_eq!(progress[0].remaining, Some(1));
    assert_eq!(outcome.sub_operations.failed, Some(1));
    peer.join().unwrap();
}

fn get_target() -> RetrieveTarget {
    RetrieveTarget::Images {
        study_uid: instance_uid(900_001),
        series_uid: instance_uid(900_002),
        sop_instance_uids: vec![instance_uid(1), instance_uid(2)],
    }
}

#[tokio::test]
async fn get_receives_objects_in_the_scp_role() {
    let (addr, peer) = Peer::run(true, |peer| {
        // The requestor asked for the SCP role only.
        let roles = peer.assoc.requestor_roles_for(CT);
        assert_eq!((roles.scu, roles.scp), (false, true));
        let (context, rq) = peer.receive();
        assert_eq!(number(&rq, tags::COMMAND_FIELD), GET);
        let (_, identifier) = peer.receive();
        let uids = identifier.element(tags::SOP_INSTANCE_UID).unwrap();
        assert_eq!(uids.to_multi_str().unwrap().len(), 2);
        let store = peer
            .assoc
            .presentation_contexts()
            .iter()
            .find(|c| c.abstract_syntax == CT && c.transfer_syntax == ELE)
            .unwrap()
            .id;
        for n in 1..=2 {
            let rq = store_request(CT, &instance_uid(n));
            peer.assoc
                .send(&pdv(store, PDataValueType::Command, rq, true))
                .unwrap();
            peer.send_data(store, &dataset(CT, n, ELE, 64));
            let (_, rsp) = peer.receive();
            assert_eq!(number(&rsp, tags::COMMAND_FIELD), 0x8001);
            assert_eq!(number(&rsp, tags::MESSAGE_ID_BEING_RESPONDED_TO), 9);
            assert_eq!(number(&rsp, tags::STATUS), 0);
            peer.respond(context, GET, 0xFF00, [2 - n as u16, n as u16, 0, 0], false);
        }
        peer.respond(context, GET, 0, [0, 2, 0, 0], false);
        peer.expect_release();
    });
    let dir = tempfile::tempdir().unwrap();
    let recorder = Recorder::new();
    let outcome = client(addr)
        .get(
            &get_target(),
            &GetOptions::default(),
            StorageConfig::new(dir.path()),
            recorder.clone(),
            |_| {},
            &token(),
        )
        .await
        .unwrap();
    assert_eq!(outcome.status, Status::SUCCESS);
    assert_eq!(outcome.sub_operations.completed, Some(2));
    assert_eq!(recorder.count(), 2);
    let peer_address = recorder.objects.lock().unwrap()[0].object.peer_address;
    assert_eq!(peer_address, Some(addr));
    let sent = tempfile::tempdir().unwrap();
    assert_same(
        &open(&recorder.path_of(2)),
        &open(&write_file(sent.path(), CT, 2, ELE, 64)),
    );
    peer.join().unwrap();
}

#[tokio::test]
async fn get_needs_the_scp_role() {
    let (addr, peer) = Peer::run(false, Peer::expect_release);
    let dir = tempfile::tempdir().unwrap();
    let result = client(addr)
        .get(
            &get_target(),
            &GetOptions::default(),
            StorageConfig::new(dir.path()),
            Recorder::new(),
            |_| {},
            &token(),
        )
        .await;
    assert!(matches!(result, Err(Error::RoleNotAccepted)), "{result:?}");
    peer.join().unwrap();
}

#[tokio::test]
async fn get_cancelled_mid_transfer_leaves_no_file() {
    let (addr, peer) = Peer::run(true, |peer| {
        peer.receive();
        peer.receive();
        let contexts = peer.assoc.presentation_contexts();
        let store = contexts.iter().find(|c| c.abstract_syntax == CT);
        let store = store.unwrap().id;
        let rq = store_request(CT, &instance_uid(1));
        for pdu in [
            pdv(store, PDataValueType::Command, rq, true),
            pdv(store, PDataValueType::Data, vec![0; 10_000], false),
        ] {
            peer.assoc.send(&pdu).unwrap();
        }
        let (_, rq) = peer.receive();
        assert_eq!(number(&rq, tags::COMMAND_FIELD), 0x0FFF);
        assert!(matches!(peer.assoc.receive(), Ok(Pdu::AbortRQ { .. })));
    });
    let dir = tempfile::tempdir().unwrap();
    let cancel = token();
    let client = client(addr);
    let (target, options) = (get_target(), GetOptions::default());
    let recorder = Recorder::new();
    let (result, ()) = tokio::join!(
        client.get(
            &target,
            &options,
            StorageConfig::new(dir.path()),
            recorder.clone(),
            |_| {},
            &cancel,
        ),
        async {
            wait_until("a file is being received", || !files(dir.path()).is_empty()).await;
            cancel.cancel();
        }
    );
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    assert!(files(dir.path()).is_empty());
    assert_eq!(recorder.count(), 0);
    peer.join().unwrap();
}
