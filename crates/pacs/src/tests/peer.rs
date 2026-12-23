//! A scripted node for C-FIND, C-MOVE and C-GET, built on `dicom-ul`, which
//! `viewer_net` does not use for its associations.

use std::net::TcpStream;

use dicom_transfer_syntax_registry::entries::{
    EXPLICIT_VR_LITTLE_ENDIAN, IMPLICIT_VR_LITTLE_ENDIAN,
};
use dicom_ul::association::Association;
use dicom_ul::association::server::{AcceptAny, Negotiation};
use dicom_ul::pdu::{PDataValue, PDataValueType, RequestorRoles};
use dicom_ul::{Pdu, ServerAssociation, ServerAssociationOptions};

use super::*;

pub const FIND: u16 = 0x0020;
pub const MOVE: u16 = 0x0021;
pub const GET: u16 = 0x0010;
pub const CANCEL: u16 = 0x0FFF;

struct Roles;

impl Negotiation for Roles {
    fn negotiate_roles(&self, _: &str, scu: bool, scp: bool) -> Option<RequestorRoles> {
        Some(RequestorRoles { scu, scp })
    }
}

pub struct Peer(ServerAssociation<TcpStream>);

/// Serve every association with `script`, each on its own thread.
pub fn serve(script: impl Fn(&mut Peer) + Send + Sync + 'static) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let script = Arc::new(script);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let script = script.clone();
            std::thread::spawn(move || {
                let assoc = ServerAssociationOptions::new()
                    .ae_access_control(AcceptAny)
                    .with_negotiation(Roles)
                    .promiscuous(true)
                    .read_timeout(Duration::from_secs(20))
                    .establish(stream)
                    .unwrap();
                script(&mut Peer(assoc));
            });
        }
    });
    port
}

fn number(command: &InMemDicomObject, tag: Tag) -> u16 {
    command.element(tag).unwrap().to_int().unwrap()
}

impl Peer {
    /// A command, or a data set. `None` after a release or abort.
    pub fn receive(&mut self) -> Option<(u8, InMemDicomObject)> {
        let mut bytes = Vec::new();
        loop {
            let data = match self.0.receive() {
                Ok(Pdu::PData { data }) => data,
                Ok(Pdu::ReleaseRQ) => {
                    let _ = self.0.send(&Pdu::ReleaseRP);
                    return None;
                }
                _ => return None,
            };
            for pdv in data {
                bytes.extend(pdv.data);
                if pdv.is_last {
                    let ts = match pdv.value_type {
                        PDataValueType::Command => IMPLICIT_VR_LITTLE_ENDIAN.erased(),
                        PDataValueType::Data => EXPLICIT_VR_LITTLE_ENDIAN.erased(),
                    };
                    let object = InMemDicomObject::read_dataset_with_ts(bytes.as_slice(), &ts);
                    return Some((pdv.presentation_context_id, object.unwrap()));
                }
            }
        }
    }

    /// The command field, the context and the identifier of a request.
    pub fn request(&mut self) -> Option<(u16, u8, InMemDicomObject)> {
        let (context, rq) = self.receive()?;
        let field = number(&rq, tags::COMMAND_FIELD);
        if number(&rq, tags::COMMAND_DATA_SET_TYPE) == 0x0101 {
            return Some((field, context, rq));
        }
        let (_, identifier) = self.receive()?;
        Some((field, context, identifier))
    }

    fn send(&mut self, context: u8, value_type: PDataValueType, data: Vec<u8>) {
        let pdu = Pdu::PData {
            data: vec![PDataValue {
                presentation_context_id: context,
                value_type,
                is_last: true,
                data,
            }],
        };
        let _ = self.0.send(&pdu);
    }

    fn send_command(&mut self, context: u8, elements: Vec<DataElement<InMemDicomObject>>) {
        let object = InMemDicomObject::command_from_element_iter(elements);
        let mut out = Vec::new();
        object
            .write_dataset_with_ts(&mut out, &IMPLICIT_VR_LITTLE_ENDIAN.erased())
            .unwrap();
        self.send(context, PDataValueType::Command, out);
    }

    pub fn send_object(&mut self, context: u8, object: &InMemDicomObject) {
        let mut data = Vec::new();
        object
            .write_dataset_with_ts(&mut data, &EXPLICIT_VR_LITTLE_ENDIAN.erased())
            .unwrap();
        self.send(context, PDataValueType::Data, data);
    }

    /// `counts` are remaining, completed, failed and warning.
    pub fn respond(
        &mut self,
        context: u8,
        request: u16,
        status: u16,
        counts: Option<[u16; 4]>,
        data: bool,
    ) {
        let us = |tag, v: u16| DataElement::new(tag, VR::US, PrimitiveValue::from(v));
        let mut elements = vec![
            us(tags::COMMAND_FIELD, request | 0x8000),
            us(tags::MESSAGE_ID_BEING_RESPONDED_TO, 1),
            us(tags::COMMAND_DATA_SET_TYPE, if data { 1 } else { 0x0101 }),
            us(tags::STATUS, status),
        ];
        if let Some([remaining, completed, failed, warning]) = counts {
            elements.extend([
                us(tags::NUMBER_OF_REMAINING_SUBOPERATIONS, remaining),
                us(tags::NUMBER_OF_COMPLETED_SUBOPERATIONS, completed),
                us(tags::NUMBER_OF_FAILED_SUBOPERATIONS, failed),
                us(tags::NUMBER_OF_WARNING_SUBOPERATIONS, warning),
            ]);
        }
        self.send_command(context, elements);
    }

    pub fn matches(&mut self, context: u8, rows: &[InMemDicomObject]) {
        for row in rows {
            self.respond(context, FIND, 0xFF00, None, true);
            self.send_object(context, row);
        }
    }

    /// C-STORE of a CT or report during a C-GET. Gives the answer.
    pub fn store(&mut self, object: &InMemDicomObject) -> Option<u16> {
        let class = object.element(tags::SOP_CLASS_UID).unwrap();
        let class = class.to_str().unwrap().into_owned();
        let uid = object.element(tags::SOP_INSTANCE_UID).unwrap();
        let uid = uid.to_str().unwrap().into_owned();
        let contexts = self.0.presentation_contexts();
        let context = contexts
            .iter()
            .find(|c| c.abstract_syntax == class && c.transfer_syntax == EXPLICIT);
        let context = context.unwrap().id;
        let us = |tag, v: u16| DataElement::new(tag, VR::US, PrimitiveValue::from(v));
        let request = vec![
            DataElement::new(tags::AFFECTED_SOP_CLASS_UID, VR::UI, class),
            us(tags::COMMAND_FIELD, 1),
            us(tags::MESSAGE_ID, 9),
            us(tags::PRIORITY, 0),
            us(tags::COMMAND_DATA_SET_TYPE, 1),
            DataElement::new(tags::AFFECTED_SOP_INSTANCE_UID, VR::UI, uid),
        ];
        self.send_command(context, request);
        self.send_object(context, object);
        let (_, answer) = self.receive()?;
        // A cancel request has no status.
        Some(answer.element(tags::STATUS).ok()?.to_int().unwrap())
    }

    /// Wait for the release.
    pub fn end(&mut self) {
        while self.receive().is_some() {}
    }
}
