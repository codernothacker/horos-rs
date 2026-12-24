//! Everything that a peer can send to our Store SCP: PDUs, commands and data
//! sets. The modules of `viewer-net` are private, so they are included here.
//! They run on a connection in memory, which is ten times as fast as a socket
//! and leaves no ports behind. Only the loop of `scp::Service` is repeated.
#![no_main]
#![allow(dead_code, unused_imports)]

#[path = "../../crates/net/src/assoc.rs"]
mod assoc;
#[path = "../../crates/net/src/command.rs"]
mod command;
#[path = "../../crates/net/src/dataset.rs"]
mod dataset;
#[path = "../../crates/net/src/error.rs"]
mod error;
#[path = "../../crates/net/src/query.rs"]
mod query;
#[path = "../../crates/net/src/receive.rs"]
mod receive;
#[path = "../../crates/net/src/scp.rs"]
mod scp;
#[path = "../../crates/net/src/scu.rs"]
mod scu;
#[path = "../../crates/net/src/status.rs"]
mod status;
#[path = "../../crates/net/src/store.rs"]
mod store;
#[path = "../../crates/net/src/tls.rs"]
mod tls;
#[path = "../../crates/net/src/uid.rs"]
pub mod uid;

pub use error::*;
pub use query::*;
pub use receive::*;
pub use scp::*;
pub use scu::*;
pub use status::*;
pub use store::*;
pub use tls::*;
pub use tokio_util::sync::CancellationToken;

use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use assoc::{Association, Ctl, Limits};
use command::{Command, elem, field};
use dicom_ul::Pdu;
use dicom_ul::pdu::{AssociationRQ, PresentationContextProposed, UserVariableItem, write_pdu};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const CT: &str = "1.2.840.10008.5.1.4.1.1.2";

struct Handler;

impl StoreHandler for Handler {
    async fn evaluate(&self, object: &ReceivedObject) -> Verdict {
        // As the program does before it keeps a file.
        let _ = viewer_dicom_core::DicomFile::open(&object.temp_path);
        // The kinds of answers, chosen by the input.
        match object.object.sop_instance_uid.len() % 3 {
            0 => Verdict::Discard(Status::SUCCESS),
            _ => Verdict::Keep,
        }
    }

    async fn stored(&self, object: StoredObject) -> Status {
        let info = dataset::inspect(&object.path);
        if let Ok(info) = info {
            let _ = dataset::reencode(&object.path, &info, uid::IMPLICIT_VR_LE);
        }
        std::fs::remove_file(&object.path).unwrap();
        Status::SUCCESS
    }
}

/// Offers verification and CT images in several syntaxes, as 1, 3, 5 and 7.
fn request() -> Vec<u8> {
    let context = |id, class: &str, syntax: &str| PresentationContextProposed {
        id,
        abstract_syntax: class.into(),
        transfer_syntaxes: vec![syntax.into()],
    };
    let mut out = Vec::new();
    let rq = Pdu::AssociationRQ(AssociationRQ {
        protocol_version: 1,
        calling_ae_title: "PEER".into(),
        called_ae_title: "OURS".into(),
        application_context_name: uid::APPLICATION_CONTEXT.into(),
        presentation_contexts: vec![
            context(1, uid::VERIFICATION, uid::IMPLICIT_VR_LE),
            context(3, CT, uid::EXPLICIT_VR_LE),
            context(5, CT, uid::IMPLICIT_VR_LE),
            context(7, CT, uid::DEFLATED_EXPLICIT_VR_LE),
        ],
        user_variables: vec![UserVariableItem::MaxLength(16384)],
    });
    write_pdu(&mut out, &rq).unwrap();
    out
}

fn fragment(out: &mut Vec<u8>, context: u8, flags: u8, data: &[u8]) {
    let len = data.len() as u32;
    out.extend([4, 0]);
    out.extend((len + 6).to_be_bytes());
    out.extend((len + 2).to_be_bytes());
    out.extend([context, flags]);
    out.extend(data);
}

/// What the peer sends. Lengths that have to fit are filled in for most
/// inputs, or else nearly all of them would end at the first PDU.
fn bytes(kind: u8, data: &[u8]) -> Vec<u8> {
    let mut out = if kind.is_multiple_of(4) {
        Vec::new()
    } else {
        request()
    };
    match kind % 4 {
        // As it is.
        0 | 1 => out.extend(data),
        // Fragments: flags and context, length, data.
        2 => {
            let mut rest = data;
            while let Some((&[head, len], after)) = rest.split_first_chunk() {
                let (part, after) = after.split_at(after.len().min(len.into()));
                fragment(&mut out, (head >> 2) & 15, head & 3, part);
                rest = after;
            }
            out.extend([5, 0, 0, 0, 0, 4, 0, 0, 0, 0]);
        }
        // A data set after a request that is fine.
        _ => {
            let context = [3, 5, 7, 3][usize::from(kind >> 2 & 3)];
            let command = Command::request(field::C_STORE_RQ, 1, CT)
                .uid(elem::AFFECTED_SOP_INSTANCE, "1.2.3.4")
                .with_data_set();
            fragment(&mut out, context, 3, &command.encode());
            let (a, b) = data.split_at(data.len() / 2);
            fragment(&mut out, context, 0, a);
            fragment(&mut out, context, 2, b);
            out.extend([5, 0, 0, 0, 0, 4, 0, 0, 0, 0]);
        }
    }
    out
}

/// As `scp::Service::serve` and `messages`.
async fn serve(
    io: tokio::io::DuplexStream,
    config: &ScpConfig,
    receiver: &Receiver<Handler>,
) -> Result<()> {
    let limits = Limits {
        max_pdu: config.max_pdu,
        association: config.association_timeout,
        read: config.idle_timeout,
        write: config.write_timeout,
    };
    let token = CancellationToken::new();
    let peer = ([127, 0, 0, 1], 1).into();
    let mut assoc = Association::accept(Box::new(io), peer, config, false, limits, &token)
        .await
        .map_err(|e| e.0)?;
    let result = async {
        loop {
            let mut ctl = Ctl::abort_on(&token);
            let Some((context, request)) = assoc.recv_command(&mut ctl).await? else {
                return Ok(());
            };
            if request.command_field()? == field::C_STORE_RQ {
                receiver
                    .receive(&mut assoc, context, &request, &mut ctl)
                    .await?;
            } else {
                receive::answer_other(&mut assoc, context, &request, &mut ctl).await?;
            }
        }
    }
    .await;
    match &result {
        Ok(()) => assoc.confirm_release().await?,
        Err(_) => assoc.abort().await,
    }
    result
}

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let Some((&kind, data)) = data.split_first() else { return };
    if kind & 0x80 != 0 {
        // Data sets alone, much faster.
        for ts in [uid::EXPLICIT_VR_LE, uid::IMPLICIT_VR_LE, uid::EXPLICIT_VR_BE] {
            let _ = dataset::scan_identity(Cursor::new(data), 0, data.len() as u64, ts);
            if let Ok(object) = dataset::decode(data, ts) {
                let _ = dataset::encode(&object, uid::IMPLICIT_VR_LE);
            }
        }
        if let Ok(command) = Command::decode(data) {
            let again = Command::decode(&command.encode()).expect("our own encoding");
            assert_eq!(again.encode(), command.encode());
        }
        return;
    }
    let sent = bytes(kind, data);
    let folder = viewer_fuzz::folder().join("store");
    // Waiting costs no time here, so a peer that says nothing is cheap.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap();
    let ended = runtime.block_on(async {
        let mut config = ScpConfig::new("OURS", StorageConfig::new(&folder));
        config.storage.durable = false;
        config.storage.max_dataset_bytes = 1 << 20;
        config.storage.prepare().await.unwrap();
        let receiver = Receiver::new(config.storage.clone(), Arc::new(Handler));
        let (ours, mut peer) = tokio::io::duplex(1 << 16);
        let peer = async {
            let (mut read, mut write) = tokio::io::split(&mut peer);
            let send = async {
                // Fails when our side has closed already.
                let _ = write.write_all(&sent).await;
                let _ = write.shutdown().await;
            };
            let mut answer = Vec::new();
            tokio::join!(send, read.read_to_end(&mut answer)).1.unwrap();
        };
        let both = async { tokio::join!(serve(ours, &config, &receiver), peer).0 };
        tokio::time::timeout(Duration::from_secs(3600), both).await
    });
    if let Err(e) = ended.expect("an association ends when the peer has gone") {
        let _ = e.to_string();
    }
    if let Some(entry) = walk(&folder).into_iter().next() {
        panic!("{} is left", entry.display());
    }
});

/// All files below a folder.
fn walk(folder: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in folder.read_dir().into_iter().flatten().flatten() {
        match entry.path() {
            path if path.is_dir() => out.extend(walk(&path)),
            path => out.push(path),
        }
    }
    out
}
