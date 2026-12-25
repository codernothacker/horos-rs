//! Everything that a server can answer to our echo, find, move, get and store.
//! `DicomClient` on a socket of this computer. The peer sends all its answers
//! at once and closes its side.
#![no_main]

use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use dicom_ul::Pdu;
use dicom_ul::pdu::{
    AssociationAC, PresentationContextResult, PresentationContextResultReason, RequestorRoles,
    UserVariableItem, write_pdu,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use viewer_net::*;

const CT: &str = "1.2.840.10008.5.1.4.1.1.2";

struct Handler;

impl StoreHandler for Handler {
    async fn stored(&self, object: StoredObject) -> Status {
        std::fs::remove_file(&object.path).unwrap();
        Status::SUCCESS
    }
}

struct State {
    runtime: tokio::runtime::Runtime,
    listener: TcpListener,
    address: SocketAddr,
    file: PathBuf,
}

fn state() -> State {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let listener = runtime
        .block_on(TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))
        .unwrap();
    let address = listener.local_addr().unwrap();
    let file = viewer_fuzz::folder().join("send.dcm");
    let set = viewer_fuzz::writer::gray16(4, 4, 16, false)
        .text(0x0008_0016, "UI", CT)
        .text(0x0008_0018, "UI", "1.2.3.4")
        .put(0x7FE0_0010, "OW", viewer_fuzz::writer::words(&[7; 16]));
    std::fs::write(&file, set.file(viewer_fuzz::writer::EXPLICIT)).unwrap();
    State {
        runtime,
        listener,
        address,
        file,
    }
}

fn accepted(contexts: u8) -> Vec<u8> {
    let result = |i: u8| PresentationContextResult {
        id: 2 * i + 1,
        reason: PresentationContextResultReason::Acceptance,
        transfer_syntax: [uid::EXPLICIT_VR_LE, uid::IMPLICIT_VR_LE][usize::from(i % 2)].into(),
    };
    let roles = RequestorRoles {
        scu: true,
        scp: true,
    };
    let ac = Pdu::AssociationAC(AssociationAC {
        protocol_version: 1,
        calling_ae_title: "OURS".into(),
        called_ae_title: "PEER".into(),
        application_context_name: "1.2.840.10008.3.1.1.1".into(),
        presentation_contexts: (0..contexts).map(result).collect(),
        user_variables: vec![
            UserVariableItem::MaxLength(16384),
            UserVariableItem::ScuScpRoleSelectionSubItem(CT.into(), roles),
        ],
    });
    let mut out = Vec::new();
    write_pdu(&mut out, &ac).unwrap();
    out
}

/// As in `net_server`.
fn answers(kind: u8, contexts: u8, data: &[u8]) -> Vec<u8> {
    let mut out = if kind.is_multiple_of(3) {
        Vec::new()
    } else {
        accepted(contexts)
    };
    if kind % 3 < 2 {
        out.extend(data);
        return out;
    }
    let mut rest = data;
    while let Some((&[head, len], after)) = rest.split_first_chunk() {
        let (part, after) = after.split_at(after.len().min(len.into()));
        let size = part.len() as u32;
        out.extend([4, 0]);
        out.extend((size + 6).to_be_bytes());
        out.extend((size + 2).to_be_bytes());
        out.extend([(head >> 2) & 15, head & 3]);
        out.extend(part);
        rest = after;
    }
    // The answer to our release.
    out.extend([6, 0, 0, 0, 0, 4, 0, 0, 0, 0]);
    out
}

async fn client(operation: u8, address: SocketAddr, file: &PathBuf) {
    let second = Duration::from_secs(5);
    let mut config = ClientConfig::new("OURS");
    config.timeouts = Timeouts {
        connect: second,
        association: second,
        response: second,
        query: second,
        write: second,
        cancel_grace: second,
        query: second,
    };
    let client = DicomClient::new(config, RemoteNode::new("127.0.0.1", address.port(), "PEER"));
    let token = CancellationToken::new();
    let target = RetrieveTarget::Study {
        study_uid: "1.2.3".into(),
    };
    let error = match operation % 5 {
        0 => client.echo(&token).await.err(),
        1 => client.find(&Query::studies(), &token).await.err(),
        2 => client.move_to(&target, "OURS", |_| {}, &token).await.err(),
        3 => {
            let options = GetOptions {
                sop_classes: vec![CT.into()],
                compressed: Vec::new(),
            };
            let mut storage = StorageConfig::new(viewer_fuzz::folder().join("get"));
            storage.durable = false;
            storage.max_dataset_bytes = 1 << 20;
            client
                .get(
                    &target,
                    &options,
                    storage,
                    Arc::new(Handler),
                    |_| {},
                    &token,
                )
                .await
                .err()
        }
        _ => client
            .store(std::slice::from_ref(file), None, |_| {}, &token)
            .await
            .err(),
    };
    if let Some(e) = error {
        let _ = e.to_string();
    }
}

thread_local! {
    static STATE: State = state();
}

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let Some((&[operation, kind], data)) = data.split_first_chunk() else { return };
    let sent = answers(kind, if operation % 5 == 3 { 2 } else { 1 }, data);
    STATE.with(|s| {
        s.runtime.block_on(async {
            let peer = async {
                let (mut stream, _) = s.listener.accept().await.unwrap();
                let (mut read, mut write) = stream.split();
                let send = async {
                    let _ = write.write_all(&sent).await;
                    let _ = write.shutdown().await;
                };
                let mut all = Vec::new();
                let _ = tokio::join!(send, read.read_to_end(&mut all));
            };
            tokio::join!(client(operation, s.address, &s.file), peer);
        });
    });
});
