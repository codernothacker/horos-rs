//! What a node can ask of us: searches and retrieves, with an archive that has two objects.
//! As in `net_server`, over a connection in memory.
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
#[path = "../../crates/net/src/serve.rs"]
mod serve;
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
pub use serve::*;
pub use status::*;
pub use store::*;
pub use tls::*;
pub use tokio_util::sync::CancellationToken;

use std::ops::ControlFlow;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use command::{Command, elem, field};
use dicom_core::{DataElement, Tag, VR};
use dicom_object::InMemDicomObject;
use dicom_ul::Pdu;
use dicom_ul::pdu::{
    AssociationRQ, PresentationContextProposed, RequestorRoles, UserVariableItem, write_pdu,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[path = "../../crates/pacs/src/matching.rs"]
mod matching;

const CT: &str = "1.2.840.10008.5.1.4.1.1.2";

struct Nobody;

impl StoreHandler for Nobody {
    async fn stored(&self, _: StoredObject) -> Status {
        panic!("nothing may be stored by who only asks")
    }
}

struct Two(Vec<PathBuf>);

impl Archive for Two {
    fn knows(&self, _: &Caller) -> bool {
        true
    }

    fn find(
        &self,
        _: &Caller,
        question: &Question,
        found: &mut dyn FnMut(Match) -> ControlFlow<()>,
        _: &CancellationToken,
    ) -> Status {
        for value in [
            "",
            "Made^Up",
            "20240115",
            "101500",
            "M\u{fc}ller",
            "7",
            "1.2.3",
        ] {
            for key in &question.keys {
                for vr in [key.vr, VR::PN, VR::DA, VR::TM, VR::IS, VR::CS] {
                    let sound = matching::is_sound(vr, &key.value);
                    let _ = matching::matches(vr, &key.value, &[value.to_owned()]);
                    let _ = matching::pieces(&key.value);
                    assert!(sound || matches!(vr, VR::DA | VR::TM));
                }
            }
            let tag = Tag(0x0010, 0x0010);
            let one = Match {
                object: InMemDicomObject::from_element_iter([DataElement::new(tag, VR::PN, value)]),
                complete: question.keys.len() % 2 == 0,
            };
            if found(one).is_break() {
                break;
            }
        }
        Status::SUCCESS
    }

    fn files(&self, _: &Caller, question: &Question) -> std::result::Result<Files, Status> {
        // Never without saying what.
        assert!(!question.value(question.level.unique_key()).is_empty());
        Ok(Files {
            paths: self.0.clone(),
            hold: Box::new(()),
        })
    }

    fn destination(&self, _: &Caller, _: &str) -> std::result::Result<DicomClient, Status> {
        Err(Status::MOVE_DESTINATION_UNKNOWN)
    }
}

/// The services as 1 to 11, and CT images that it wants to get as 13.
const MODELS: [&str; 6] = [
    uid::STUDY_ROOT_FIND,
    uid::STUDY_ROOT_MOVE,
    uid::STUDY_ROOT_GET,
    uid::PATIENT_ROOT_FIND,
    uid::PATIENT_ROOT_MOVE,
    uid::PATIENT_ROOT_GET,
];

fn request() -> Vec<u8> {
    let context = |id, class: &str, syntax: &str| PresentationContextProposed {
        id,
        abstract_syntax: class.into(),
        transfer_syntaxes: vec![syntax.into()],
    };
    let mut contexts: Vec<_> = (1..)
        .step_by(2)
        .zip(MODELS)
        .map(|(id, class)| context(id, class, uid::IMPLICIT_VR_LE))
        .collect();
    contexts.push(context(13, CT, uid::EXPLICIT_VR_LE));
    let roles = RequestorRoles {
        scu: false,
        scp: true,
    };
    let rq = Pdu::AssociationRQ(AssociationRQ {
        protocol_version: 1,
        calling_ae_title: "PEER".into(),
        called_ae_title: "OURS".into(),
        application_context_name: uid::APPLICATION_CONTEXT.into(),
        presentation_contexts: contexts,
        user_variables: vec![
            UserVariableItem::MaxLength(16384),
            UserVariableItem::ScuScpRoleSelectionSubItem(CT.into(), roles),
        ],
    });
    let mut out = Vec::new();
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

/// What the peer sends: a request that is fine with this identifier, and after it an answer to
/// each object and a C-CANCEL, or fragments with flags and context, length, data.
fn bytes(kind: u8, data: &[u8]) -> Vec<u8> {
    let mut out = request();
    if kind & 0x40 != 0 {
        let mut rest = data;
        while let Some((&[head, len], after)) = rest.split_first_chunk() {
            let (part, after) = after.split_at(after.len().min(len.into()));
            fragment(&mut out, (head >> 2) & 15, head & 3, part);
            rest = after;
        }
    } else {
        let model = usize::from(kind & 7) % 6;
        let context = model as u8 * 2 + 1;
        let command = [field::C_FIND_RQ, field::C_MOVE_RQ, field::C_GET_RQ][model % 3];
        let mut request = Command::request(command, 7, MODELS[model]).with_data_set();
        if command == field::C_MOVE_RQ {
            request = request.ae(elem::MOVE_DESTINATION, "SOMEWHERE");
        }
        fragment(&mut out, context, 3, &request.encode());
        fragment(&mut out, context, 2, data);
        if command == field::C_GET_RQ {
            for id in 1..=2 {
                let sent = Command::request(field::C_STORE_RQ, id, CT);
                let status = Status(u16::from(kind & 8) << 8);
                fragment(&mut out, 13, 3, &sent.response(status).unwrap().encode());
            }
        }
        if kind & 16 != 0 {
            let cancel = Command::cancel(7);
            fragment(&mut out, context, 3, &cancel.encode());
        }
    }
    out.extend([5, 0, 0, 0, 0, 4, 0, 0, 0, 0]);
    out
}

libfuzzer_sys::fuzz_target!(init: viewer_fuzz::setup(), |data: &[u8]| {
    let Some((&kind, data)) = data.split_first() else { return };
    if kind & 0x80 != 0 {
        // The identifier alone, much faster.
        if let Ok(object) = dataset::decode(data, uid::IMPLICIT_VR_LE) {
            for root in [Root::Patient, Root::Study] {
                let _ = Question::read(root, &object, kind & 1 != 0);
            }
        }
        return;
    }
    let sent = bytes(kind, data);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap();
    let ended = runtime.block_on(async {
        let mut config = ScpConfig::new("OURS", StorageConfig::new("nowhere"));
        config.receives = false;
        let tokens = (CancellationToken::new(), CancellationToken::new());
        let archive = Arc::new(Two(files()));
        let service = scp::Service::new(config, Nobody, Some(archive), tokens);
        let (ours, mut peer) = tokio::io::duplex(1 << 16);
        let address = ([127, 0, 0, 1], 1).into();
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
        let talk = service.talk(Box::new(ours), address, 1, false);
        let both = async { tokio::join!(talk, peer).0 };
        tokio::time::timeout(Duration::from_secs(24 * 3600), both).await
    });
    if let Err(e) = ended.expect("an association ends when the peer has gone") {
        let _ = e.to_string();
    }
});

/// Two objects to send, made once.
fn files() -> Vec<PathBuf> {
    use dicom_object::meta::FileMetaTableBuilder;
    let folder = viewer_fuzz::folder().join("answers");
    let make = |n: u32| {
        let path = folder.join(n.to_string());
        if !path.exists() {
            std::fs::create_dir_all(&folder).unwrap();
            let object = InMemDicomObject::from_element_iter([
                DataElement::new(Tag(0x0008, 0x0016), VR::UI, CT),
                DataElement::new(Tag(0x0008, 0x0018), VR::UI, format!("1.2.3.{n}")),
            ]);
            let meta = FileMetaTableBuilder::new().transfer_syntax(uid::EXPLICIT_VR_LE);
            object
                .with_meta(meta)
                .unwrap()
                .write_to_file(&path)
                .unwrap();
        }
        path
    };
    vec![make(1), make(2)]
}
