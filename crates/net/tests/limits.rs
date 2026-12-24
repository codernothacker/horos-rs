//! Lengths claimed by files and peers must not decide what is allocated.

mod common;

use common::*;
use dicom_core::{DataElement, VR};
use dicom_dictionary_std::tags;
use dicom_object::InMemDicomObject;
use dicom_ul::pdu::PDataValueType;
use dicom_ul::{Pdu, ServerAssociationOptions};
use std::alloc::{GlobalAlloc, Layout, System};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use viewer_net::*;

/// Largest single allocation of this process.
static LARGEST: AtomicUsize = AtomicUsize::new(0);
/// More than anything here needs, and far less than what is claimed.
const ENOUGH: usize = 8 << 20;

struct Watch;

#[global_allocator]
static WATCH: Watch = Watch;

// SAFETY: every call is passed on unchanged to the system allocator.
unsafe impl GlobalAlloc for Watch {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LARGEST.fetch_max(layout.size(), Ordering::Relaxed);
        // SAFETY: as promised by the caller.
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        LARGEST.fetch_max(layout.size(), Ordering::Relaxed);
        // SAFETY: as promised by the caller.
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        LARGEST.fetch_max(size, Ordering::Relaxed);
        // SAFETY: as promised by the caller.
        unsafe { System.realloc(p, layout, size) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        // SAFETY: as promised by the caller.
        unsafe { System.dealloc(p, layout) }
    }
}

#[track_caller]
fn assert_small_allocations() {
    let largest = LARGEST.load(Ordering::Relaxed);
    assert!(largest <= ENOUGH, "{largest} bytes were allocated at once");
}

/// An explicit element with a 32-bit length.
fn long_element(group: u16, element: u16, vr: &[u8; 2], len: u32) -> Vec<u8> {
    let mut out = [group.to_le_bytes(), element.to_le_bytes()].concat();
    out.extend_from_slice(vr);
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&len.to_le_bytes());
    out
}

async fn send_to_implicit_only(files: &[PathBuf]) -> Vec<StoreOutcome> {
    let dir = tempfile::tempdir().unwrap();
    let mut config = scp_config(dir.path());
    config.transfer_syntaxes = vec![ILE.into()];
    let server = ScpServer::bind(config, Recorder::new()).await.unwrap();
    let report = client(server.local_addr())
        .store(files, None, |_| {}, &token())
        .await
        .unwrap();
    server.shutdown().await;
    report.items.into_iter().map(|i| i.outcome).collect()
}

fn changed(dir: &Path, name: &str, n: u32, change: impl Fn(&mut Vec<u8>)) -> PathBuf {
    let mut bytes = std::fs::read(write_file(dir, CT, n, ELE, 8)).unwrap();
    change(&mut bytes);
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

#[tokio::test]
async fn damaged_files_are_not_believed() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let files = [
        // The SOP class UID in the header claims almost 4 GiB.
        changed(dir, "uid", 1, |b| {
            let rest = b.split_off(144);
            b.extend(long_element(2, 2, b"UN", 0xFFFF_FFF0));
            b.extend(rest);
        }),
        // Only the length of the group is wrong, and it is not needed.
        changed(dir, "group", 2, |b| b[140..144].fill(0xFF)),
        // An element of the data set, which has to be re-encoded.
        changed(dir, "element", 3, |b| {
            b.extend(long_element(0x7FE1, 0x10, b"OB", 0xFFFF_FFF0));
        }),
    ];
    let outcomes = send_to_implicit_only(&files).await;
    let sent = StoreOutcome::Answered {
        status: Status::SUCCESS,
        transfer_syntax: ILE.into(),
    };
    assert_eq!(
        outcomes,
        [
            StoreOutcome::Unreadable,
            sent,
            StoreOutcome::TranscodeFailed
        ]
    );
    assert_small_allocations();
}

/// Answers one C-FIND with a match of these bytes.
fn answer_find(data: Vec<u8>) -> (SocketAddr, std::thread::JoinHandle<()>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let thread = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut assoc = ServerAssociationOptions::new()
            .accept_any()
            .ae_title("PEER")
            .with_abstract_syntax(uid::STUDY_ROOT_FIND)
            .with_transfer_syntax(ELE)
            .read_timeout(Duration::from_secs(10))
            .establish(stream)
            .unwrap();
        let Pdu::PData { data: request } = assoc.receive().unwrap() else {
            panic!("no request");
        };
        let context = request[0].presentation_context_id;
        assoc.receive().unwrap();
        let rsp = command(
            &[],
            &[
                (tags::COMMAND_FIELD, 0x8020),
                (tags::MESSAGE_ID_BEING_RESPONDED_TO, 1),
                (tags::COMMAND_DATA_SET_TYPE, 1),
                (tags::STATUS, 0xFF00),
            ],
        );
        assoc
            .send(&pdv(context, PDataValueType::Command, rsp, true))
            .unwrap();
        let count = data.chunks(16_000).count();
        for (i, chunk) in data.chunks(16_000).enumerate() {
            let last = i + 1 == count;
            let pdu = pdv(context, PDataValueType::Data, chunk.to_vec(), last);
            assoc.send(&pdu).unwrap();
        }
        // An abort, as the match cannot be read.
        let _ = assoc.receive();
    });
    (addr, thread)
}

#[tokio::test]
async fn hostile_matches_are_refused() {
    let mut nested = Vec::new();
    for _ in 0..50_000 {
        nested.extend(long_element(0x0008, 0x1110, b"SQ", u32::MAX));
        nested.extend([0xFE, 0xFF, 0x00, 0xE0, 0xFF, 0xFF, 0xFF, 0xFF]);
    }
    // In an item as well as at the top.
    let mut inner = long_element(0x0008, 0x1110, b"SQ", u32::MAX);
    inner.extend([0xFE, 0xFF, 0x00, 0xE0, 0xFF, 0xFF, 0xFF, 0xFF]);
    inner.extend(long_element(0x0010, 0x0010, b"UN", 0xFFFF_FFF0));
    let pixels = [
        long_element(0x7FE0, 0x0010, b"OB", u32::MAX),
        vec![0xFE, 0xFF, 0x00, 0xE0, 0xF0, 0xFF, 0xFF, 0xFF],
    ];
    let claims = [
        long_element(0x0010, 0x0010, b"UN", 0xFFFF_FFF0),
        inner,
        pixels.concat(),
        nested,
    ];
    for data in claims {
        let (addr, peer) = answer_find(data);
        let result = client(addr).find(&Query::studies(), &token()).await;
        assert!(matches!(result, Err(Error::Dataset)), "{result:?}");
        peer.join().unwrap();
    }
    assert_small_allocations();
}

/// Real sequences are not that deep, but some depth is normal.
#[tokio::test]
async fn nested_sequences_are_read() {
    let ts = dicom_transfer_syntax_registry::entries::EXPLICIT_VR_LITTLE_ENDIAN.erased();
    let mut object = InMemDicomObject::from_element_iter([DataElement::new(
        tags::STUDY_INSTANCE_UID,
        VR::UI,
        "1.2.3",
    )]);
    for _ in 0..20 {
        object = InMemDicomObject::from_element_iter([DataElement::new(
            tags::REFERENCED_STUDY_SEQUENCE,
            VR::SQ,
            dicom_core::value::DataSetSequence::from(vec![object]),
        )]);
    }
    let mut data = Vec::new();
    object.write_dataset_with_ts(&mut data, &ts).unwrap();
    let (addr, peer) = answer_find(data.clone());
    // The peer sends no final response, so take the match and leave.
    let mut found = None;
    let _ = client(addr)
        .find_each(
            &Query::studies(),
            |m| {
                found = Some(m);
                std::ops::ControlFlow::Break(())
            },
            &token(),
        )
        .await;
    let mut again = Vec::new();
    let found = found.unwrap();
    found.write_dataset_with_ts(&mut again, &ts).unwrap();
    assert_eq!(again, data);
    peer.join().unwrap();
}
