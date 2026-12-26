//! DIMSE command sets: flat, Implicit VR Little Endian, group 0000.

use crate::error::{Error, ProtocolError, Result};
use crate::status::Status;
use crate::uid;
use dicom_core::Tag;
use std::collections::BTreeMap;

pub(crate) mod field {
    pub const C_STORE_RQ: u16 = 0x0001;
    pub const C_GET_RQ: u16 = 0x0010;
    pub const C_FIND_RQ: u16 = 0x0020;
    pub const C_MOVE_RQ: u16 = 0x0021;
    pub const C_ECHO_RQ: u16 = 0x0030;
    pub const C_CANCEL_RQ: u16 = 0x0FFF;
    pub const N_EVENT_REPORT_RQ: u16 = 0x0100;
    pub const N_GET_RQ: u16 = 0x0110;
    pub const N_SET_RQ: u16 = 0x0120;
    pub const N_ACTION_RQ: u16 = 0x0130;
    pub const N_CREATE_RQ: u16 = 0x0140;
    pub const N_DELETE_RQ: u16 = 0x0150;
    /// Bit set in the command field of every response.
    pub const RESPONSE: u16 = 0x8000;
}

/// Element numbers in group 0000.
pub(crate) mod elem {
    pub const AFFECTED_SOP_CLASS: u16 = 0x0002;
    pub const REQUESTED_SOP_CLASS: u16 = 0x0003;
    pub const COMMAND_FIELD: u16 = 0x0100;
    pub const MESSAGE_ID: u16 = 0x0110;
    pub const RESPONDED_ID: u16 = 0x0120;
    pub const MOVE_DESTINATION: u16 = 0x0600;
    pub const PRIORITY: u16 = 0x0700;
    pub const DATA_SET_TYPE: u16 = 0x0800;
    pub const STATUS: u16 = 0x0900;
    pub const AFFECTED_SOP_INSTANCE: u16 = 0x1000;
    pub const REQUESTED_SOP_INSTANCE: u16 = 0x1001;
    pub const EVENT_TYPE: u16 = 0x1002;
    pub const ATTRIBUTES: u16 = 0x1005;
    pub const ACTION_TYPE: u16 = 0x1008;
    pub const REMAINING: u16 = 0x1020;
    pub const COMPLETED: u16 = 0x1021;
    pub const FAILED: u16 = 0x1022;
    pub const WARNING: u16 = 0x1023;
    pub const MOVE_ORIGINATOR: u16 = 0x1030;
    pub const MOVE_ORIGINATOR_ID: u16 = 0x1031;
}

const NO_DATA_SET: u16 = 0x0101;

#[derive(Default)]
pub(crate) struct Command(BTreeMap<u16, Vec<u8>>);

impl Command {
    /// A request, without a data set until [`Command::with_data_set`].
    pub fn request(command: u16, message_id: u16, sop_class: &str) -> Self {
        Self::default()
            .uid(elem::AFFECTED_SOP_CLASS, sop_class)
            .u16(elem::COMMAND_FIELD, command)
            .u16(elem::MESSAGE_ID, message_id)
            .u16(elem::DATA_SET_TYPE, NO_DATA_SET)
    }

    /// A request that still lacks its SOP class.
    pub fn to_be_completed(command: u16, message_id: u16) -> Self {
        Self::default()
            .u16(elem::COMMAND_FIELD, command)
            .u16(elem::MESSAGE_ID, message_id)
            .u16(elem::DATA_SET_TYPE, NO_DATA_SET)
    }

    pub fn cancel(message_id: u16) -> Self {
        Self::default()
            .u16(elem::COMMAND_FIELD, field::C_CANCEL_RQ)
            .u16(elem::RESPONDED_ID, message_id)
            .u16(elem::DATA_SET_TYPE, NO_DATA_SET)
    }

    /// The response to `self`, echoing its affected SOP class and instance.
    pub fn response(&self, status: Status) -> Result<Self> {
        let mut rsp = Self::default()
            .u16(elem::COMMAND_FIELD, self.command_field()? | field::RESPONSE)
            .u16(elem::RESPONDED_ID, self.message_id()?)
            .u16(elem::DATA_SET_TYPE, NO_DATA_SET)
            .u16(elem::STATUS, status.code());
        for e in [elem::AFFECTED_SOP_CLASS, elem::AFFECTED_SOP_INSTANCE] {
            if let Some(v) = self.0.get(&e).filter(|v| v.len() <= 64) {
                rsp.0.insert(e, v.clone());
            }
        }
        Ok(rsp)
    }

    pub fn with_data_set(self) -> Self {
        self.u16(elem::DATA_SET_TYPE, 0x0001)
    }

    pub fn u16(mut self, element: u16, value: u16) -> Self {
        self.0.insert(element, value.to_le_bytes().to_vec());
        self
    }

    pub fn tags(mut self, element: u16, tags: &[Tag]) -> Self {
        let numbers = tags.iter().flat_map(|t| [t.group(), t.element()]);
        self.0
            .insert(element, numbers.flat_map(u16::to_le_bytes).collect());
        self
    }

    pub fn uid(self, element: u16, value: &str) -> Self {
        self.text(element, value, 0)
    }

    pub fn ae(self, element: u16, value: &str) -> Self {
        self.text(element, value, b' ')
    }

    fn text(mut self, element: u16, value: &str, pad: u8) -> Self {
        let mut v = value.as_bytes().to_vec();
        if v.len() % 2 == 1 {
            v.push(pad);
        }
        self.0.insert(element, v);
        self
    }

    pub fn get_u16(&self, element: u16) -> Option<u16> {
        let v: [u8; 2] = self.0.get(&element)?.as_slice().try_into().ok()?;
        Some(u16::from_le_bytes(v))
    }

    pub fn get_uid(&self, element: u16) -> Option<&str> {
        let v = std::str::from_utf8(self.0.get(&element)?).ok()?;
        Some(uid::trim(v))
    }

    fn require_u16(&self, element: u16) -> Result<u16> {
        self.get_u16(element)
            .ok_or(Error::Protocol(ProtocolError::MalformedCommand))
    }

    pub fn command_field(&self) -> Result<u16> {
        self.require_u16(elem::COMMAND_FIELD)
    }

    pub fn message_id(&self) -> Result<u16> {
        self.require_u16(elem::MESSAGE_ID)
    }

    /// Of a C-CANCEL-RQ, the id of the message that it is about.
    pub fn cancelled_id(&self) -> Result<u16> {
        if self.command_field()? != field::C_CANCEL_RQ {
            return Err(ProtocolError::UnexpectedCommand.into());
        }
        self.require_u16(elem::RESPONDED_ID)
    }

    pub fn status(&self) -> Result<Status> {
        self.require_u16(elem::STATUS).map(Status)
    }

    pub fn has_data_set(&self) -> Result<bool> {
        Ok(self.require_u16(elem::DATA_SET_TYPE)? != NO_DATA_SET)
    }

    /// Check that `self` is the response to the given request.
    pub fn expect_response(&self, request: u16, message_id: u16) -> Result<()> {
        if self.command_field()? != request | field::RESPONSE {
            return Err(ProtocolError::UnexpectedCommand.into());
        }
        if self.require_u16(elem::RESPONDED_ID)? != message_id {
            return Err(ProtocolError::UnexpectedMessageId.into());
        }
        Ok(())
    }

    pub fn encode(&self) -> Vec<u8> {
        fn put(out: &mut Vec<u8>, element: u16, value: &[u8]) {
            out.extend_from_slice(&[0, 0]);
            out.extend_from_slice(&element.to_le_bytes());
            out.extend_from_slice(&(value.len() as u32).to_le_bytes());
            out.extend_from_slice(value);
        }
        let mut body = Vec::new();
        for (element, value) in &self.0 {
            put(&mut body, *element, value);
        }
        let mut out = Vec::with_capacity(body.len() + 12);
        put(&mut out, 0, &(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    pub fn decode(mut data: &[u8]) -> Result<Self> {
        const MALFORMED: Error = Error::Protocol(ProtocolError::MalformedCommand);
        let mut out = BTreeMap::new();
        while !data.is_empty() {
            let (header, rest) = data.split_first_chunk::<8>().ok_or(MALFORMED)?;
            let [g0, g1, e0, e1, len @ ..] = *header;
            let len = u32::from_le_bytes(len) as usize;
            if (g0, g1) != (0, 0) || rest.len() < len {
                return Err(MALFORMED);
            }
            let (value, rest) = rest.split_at(len);
            let element = u16::from_le_bytes([e0, e1]);
            if element != 0 {
                out.insert(element, value.to_vec());
            }
            data = rest;
        }
        Ok(Self(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let c = Command::request(field::C_ECHO_RQ, 7, uid::VERIFICATION);
        let bytes = c.encode();
        assert_eq!(bytes.len() % 2, 0);
        let d = Command::decode(&bytes).unwrap();
        assert_eq!(d.command_field().unwrap(), field::C_ECHO_RQ);
        assert_eq!(d.message_id().unwrap(), 7);
        assert_eq!(d.get_uid(elem::AFFECTED_SOP_CLASS), Some(uid::VERIFICATION));
        assert!(!d.has_data_set().unwrap());
        let r = d.response(Status::SUCCESS).unwrap();
        r.expect_response(field::C_ECHO_RQ, 7).unwrap();
        assert!(r.expect_response(field::C_ECHO_RQ, 8).is_err());
    }

    #[test]
    fn truncated_or_foreign_input_is_rejected() {
        let bytes = Command::request(field::C_ECHO_RQ, 7, uid::VERIFICATION).encode();
        for n in [1, 9, bytes.len() - 1] {
            assert!(Command::decode(&bytes[..n]).is_err());
        }
        assert!(Command::decode(&[8, 0, 0, 0, 0, 0, 0, 0]).is_err());
        assert!(Command::decode(&[0, 0, 2, 0, 255, 255, 255, 255]).is_err());
    }
}
