//! Synthetic data and peers. The peers use the association types of
//! `dicom-ul`, which the library itself does not, as a second implementation.
#![allow(dead_code)]

use dicom_core::value::PixelFragmentSequence;
use dicom_core::{DataElement, PrimitiveValue, Tag, VR};
use dicom_dictionary_std::{tags, uids};
use dicom_object::meta::FileMetaTableBuilder;
use dicom_object::{DefaultDicomObject, InMemDicomObject};
use dicom_transfer_syntax_registry::entries::IMPLICIT_VR_LITTLE_ENDIAN;
use dicom_ul::pdu::{PDataValue, PDataValueType};
use dicom_ul::{ClientAssociation, ClientAssociationOptions, Pdu};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use viewer_net::*;

pub const CT: &str = uids::CT_IMAGE_STORAGE;
pub const SC: &str = uids::SECONDARY_CAPTURE_IMAGE_STORAGE;
pub const ELE: &str = uid::EXPLICIT_VR_LE;
pub const ILE: &str = uid::IMPLICIT_VR_LE;
pub const JPEG: &str = uids::JPEG_BASELINE8_BIT;

pub fn token() -> CancellationToken {
    CancellationToken::new()
}

pub fn instance_uid(n: u32) -> String {
    format!("1.2.826.0.1.3680043.10.999.1.{n}")
}

/// A synthetic image. With a compressed syntax the pixel data is just bytes.
pub fn dataset(class: &str, n: u32, ts: &str, side: u16) -> InMemDicomObject {
    let us = |tag: Tag, v: u16| DataElement::new(tag, VR::US, PrimitiveValue::from(v));
    let mut object = InMemDicomObject::from_element_iter([
        DataElement::new(tags::SPECIFIC_CHARACTER_SET, VR::CS, "ISO_IR 192"),
        DataElement::new(tags::SOP_CLASS_UID, VR::UI, class),
        DataElement::new(tags::SOP_INSTANCE_UID, VR::UI, instance_uid(n)),
        DataElement::new(tags::STUDY_DATE, VR::DA, "20200101"),
        DataElement::new(tags::MODALITY, VR::CS, "OT"),
        DataElement::new(tags::PATIENT_NAME, VR::PN, "Synthétique^Test"),
        DataElement::new(tags::PATIENT_ID, VR::LO, "SYNTH-1"),
        DataElement::new(tags::STUDY_INSTANCE_UID, VR::UI, instance_uid(900_001)),
        DataElement::new(tags::SERIES_INSTANCE_UID, VR::UI, instance_uid(900_002)),
        DataElement::new(tags::INSTANCE_NUMBER, VR::IS, n.to_string()),
        DataElement::new(tags::PHOTOMETRIC_INTERPRETATION, VR::CS, "MONOCHROME2"),
        us(tags::SAMPLES_PER_PIXEL, 1),
        us(tags::ROWS, side),
        us(tags::COLUMNS, side),
        us(tags::BITS_ALLOCATED, 16),
        us(tags::BITS_STORED, 16),
        us(tags::HIGH_BIT, 15),
        us(tags::PIXEL_REPRESENTATION, 0),
    ]);
    let pixels: Vec<u16> = (0..u32::from(side) * u32::from(side))
        .map(|i| (i.wrapping_mul(31) + n) as u16)
        .collect();
    if ts == ELE || ts == ILE {
        object.put(DataElement::new(
            tags::PIXEL_DATA,
            VR::OW,
            PrimitiveValue::U16(pixels.into()),
        ));
    } else {
        let bytes: Vec<u8> = pixels.iter().flat_map(|p| p.to_le_bytes()).collect();
        object.put(DataElement::new(
            tags::PIXEL_DATA,
            VR::OB,
            PixelFragmentSequence::new_fragments(vec![bytes]),
        ));
    }
    object
}

pub fn write_file(dir: &Path, class: &str, n: u32, ts: &str, side: u16) -> PathBuf {
    let path = dir.join(format!("source-{n}"));
    dataset(class, n, ts, side)
        .with_meta(FileMetaTableBuilder::new().transfer_syntax(ts))
        .unwrap()
        .write_to_file(&path)
        .unwrap();
    path
}

pub fn open(path: &Path) -> DefaultDicomObject {
    dicom_object::open_file(path).unwrap()
}

/// Compare objects by tag, VR and value. `==` does not work for encapsulated
/// pixel data, whose undefined length is not equal to itself.
pub fn assert_same(a: &InMemDicomObject, b: &InMemDicomObject) {
    assert!(a.tags().eq(b.tags()));
    for (a, b) in a.iter().zip(b.iter()) {
        let tag = a.header().tag;
        assert_eq!(a.header().vr, b.header().vr, "{tag}");
        assert_eq!(a.fragments(), b.fragments(), "{tag}");
        if a.fragments().is_none() {
            assert_eq!(a.to_bytes().unwrap(), b.to_bytes().unwrap(), "{tag}");
        }
    }
}

/// Encoded data set of a file, without preamble and meta information.
pub fn dataset_bytes(path: &Path) -> Vec<u8> {
    let data = std::fs::read(path).unwrap();
    let group_length = u32::from_le_bytes(data[140..144].try_into().unwrap()) as usize;
    data[144 + group_length..].to_vec()
}

/// All files below a directory.
pub fn files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(files(&path));
        } else {
            out.push(path);
        }
    }
    out
}

pub async fn wait_until(what: &str, condition: impl Fn() -> bool) {
    for _ in 0..500 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting until {what}");
}

/// Handler which records what it stored and answers with preset values.
pub struct Recorder {
    pub begin: Result<(), Status>,
    pub verdict: Verdict,
    pub stored: Status,
    pub objects: Mutex<Vec<StoredObject>>,
    pub events: Mutex<Vec<AssociationEvent>>,
}

impl Default for Recorder {
    fn default() -> Self {
        Self {
            begin: Ok(()),
            verdict: Verdict::Keep,
            stored: Status::SUCCESS,
            objects: Mutex::default(),
            events: Mutex::default(),
        }
    }
}

impl Recorder {
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    pub fn count(&self) -> usize {
        self.objects.lock().unwrap().len()
    }

    /// Path of a stored instance.
    pub fn path_of(&self, n: u32) -> PathBuf {
        let uid = instance_uid(n);
        let objects = self.objects.lock().unwrap();
        let object = objects.iter().find(|o| o.object.sop_instance_uid == uid);
        object.unwrap().path.clone()
    }
}

impl StoreHandler for Recorder {
    async fn begin(&self, _: &IncomingObject) -> Result<(), Status> {
        self.begin
    }

    async fn evaluate(&self, object: &ReceivedObject) -> Verdict {
        assert!(object.temp_path.is_file());
        self.verdict
    }

    async fn stored(&self, object: StoredObject) -> Status {
        assert!(object.path.is_file());
        self.objects.lock().unwrap().push(object);
        self.stored
    }

    fn association(&self, event: &AssociationEvent) {
        self.events.lock().unwrap().push(event.clone());
    }
}

pub fn scp_config(dir: &Path) -> ScpConfig {
    let mut config = ScpConfig::new("TEST-SCP", StorageConfig::new(dir));
    config.bind = "127.0.0.1:0".parse().unwrap();
    config.storage.durable = false;
    config
}

pub fn client(addr: SocketAddr) -> DicomClient {
    client_with(RemoteNode::new("127.0.0.1", addr.port(), "TEST-SCP"))
}

pub fn client_with(remote: RemoteNode) -> DicomClient {
    let mut config = ClientConfig::new("TEST-SCU");
    config.timeouts = Timeouts {
        query: Duration::from_secs(20),
        connect: Duration::from_secs(5),
        association: Duration::from_secs(5),
        response: Duration::from_secs(20),
        write: Duration::from_secs(5),
        cancel_grace: Duration::from_millis(300),
    };
    DicomClient::new(config, remote)
}

// ---- dicom-ul peers ----

pub type RawClient = ClientAssociation<TcpStream>;

pub fn raw_client(addr: SocketAddr, class: &str) -> RawClient {
    ClientAssociationOptions::new()
        .calling_ae_title("RAW-SCU")
        .called_ae_title("TEST-SCP")
        .with_presentation_context(class.to_owned(), vec![ELE.to_owned()])
        .read_timeout(Duration::from_secs(10))
        .establish(addr)
        .unwrap()
}

pub fn pdv(context: u8, value_type: PDataValueType, data: Vec<u8>, is_last: bool) -> Pdu {
    Pdu::PData {
        data: vec![PDataValue {
            presentation_context_id: context,
            value_type,
            is_last,
            data,
        }],
    }
}

/// Encode a command. `text` elements are UIDs or AE titles, `numbers` are US.
pub fn command(text: &[(Tag, &str)], numbers: &[(Tag, u16)]) -> Vec<u8> {
    let text = text
        .iter()
        .map(|(t, v)| DataElement::new(*t, VR::UI, PrimitiveValue::from(*v)));
    let numbers = numbers
        .iter()
        .map(|(t, v)| DataElement::new(*t, VR::US, PrimitiveValue::from(*v)));
    let object = InMemDicomObject::command_from_element_iter(text.chain(numbers));
    let mut out = Vec::new();
    object
        .write_dataset_with_ts(&mut out, &IMPLICIT_VR_LITTLE_ENDIAN.erased())
        .unwrap();
    out
}

pub fn store_request(class: &str, instance: &str) -> Vec<u8> {
    command(
        &[
            (tags::AFFECTED_SOP_CLASS_UID, class),
            (tags::AFFECTED_SOP_INSTANCE_UID, instance),
        ],
        &[
            (tags::COMMAND_FIELD, 0x0001),
            (tags::MESSAGE_ID, 9),
            (tags::PRIORITY, 0),
            (tags::COMMAND_DATA_SET_TYPE, 1),
        ],
    )
}

pub fn parse_command(data: &[u8]) -> InMemDicomObject {
    InMemDicomObject::read_dataset_with_ts(data, &IMPLICIT_VR_LITTLE_ENDIAN.erased()).unwrap()
}

pub fn number(command: &InMemDicomObject, tag: Tag) -> u16 {
    command.element(tag).unwrap().to_int().unwrap()
}

/// Send a complete C-STORE with a raw client and return the status.
pub fn raw_store(raw: &mut RawClient, class: &str, instance: &str, data: Vec<u8>) -> u16 {
    let request = store_request(class, instance);
    raw.send(&pdv(1, PDataValueType::Command, request, true))
        .unwrap();
    raw.send(&pdv(1, PDataValueType::Data, data, true)).unwrap();
    match raw.receive().unwrap() {
        Pdu::PData { data } => number(&parse_command(&data[0].data), tags::STATUS),
        other => panic!("unexpected {}", other.short_description()),
    }
}
