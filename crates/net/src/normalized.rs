//! SCU side of the services with "N-": create, set, get, action and delete, as printers want
//! them. Unlike the other operations, many calls share one association.

use crate::assoc::{Association, Ctl};
use crate::command::{Command, elem, field};
use crate::dataset;
use crate::error::{ProtocolError, Result};
use crate::scu::{DicomClient, uncompressed_context};
use crate::status::Status;
use crate::uid;
use dicom_core::Tag;
use dicom_object::InMemDicomObject;
use std::collections::VecDeque;
use tokio_util::sync::CancellationToken;

/// Answers and events are texts and numbers.
const MAX_ANSWER: usize = 1 << 20;
/// Events that nobody has asked for are answered and forgotten.
const MAX_EVENTS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Get,
    Set,
    /// With its Action Type ID.
    Action(u16),
    Create,
    Delete,
}

impl Service {
    fn code(self) -> u16 {
        match self {
            Self::Get => field::N_GET_RQ,
            Self::Set => field::N_SET_RQ,
            Self::Action(_) => field::N_ACTION_RQ,
            Self::Create => field::N_CREATE_RQ,
            Self::Delete => field::N_DELETE_RQ,
        }
    }
}

/// One request.
#[derive(Clone, Copy, Debug)]
pub struct Call<'a> {
    pub service: Service,
    /// Under which presentation context: the SOP class itself, or the meta class it belongs to.
    pub context: &'a str,
    pub sop_class: &'a str,
    /// `None` lets the peer choose one, when something is created.
    pub sop_instance: Option<&'a str>,
    /// What is wanted of a [`Service::Get`]. Empty for everything.
    pub attributes: &'a [Tag],
    pub data: Option<&'a InMemDicomObject>,
}

/// The answer to a request, whatever its status is.
#[derive(Clone, Debug)]
pub struct Answer {
    pub status: Status,
    /// The instance that the peer names.
    pub sop_instance: Option<String>,
    pub data: Option<InMemDicomObject>,
}

/// Something that the peer reported on its own.
#[derive(Clone, Debug)]
pub struct Event {
    pub sop_class: String,
    pub sop_instance: String,
    pub kind: u16,
    pub data: Option<InMemDicomObject>,
}

/// An open association for calls. When it is dropped, the connection just ends: use
/// [`Session::release`] or [`Session::abort`].
pub struct Session {
    assoc: Association,
    message: u16,
    events: VecDeque<Event>,
}

impl DicomClient {
    /// Opens an association for these SOP classes, in the uncompressed transfer syntaxes. Those
    /// that the peer does not know are missing in it, see [`Session::accepts`].
    pub async fn open(&self, classes: &[&str], cancel: &CancellationToken) -> Result<Session> {
        let contexts = classes.iter().map(|c| uncompressed_context(c)).collect();
        let assoc = self.associate(contexts, Vec::new(), cancel).await?;
        Ok(Session {
            assoc,
            message: 0,
            events: VecDeque::new(),
        })
    }
}

impl Session {
    pub fn accepts(&self, sop_class: &str) -> bool {
        self.assoc.context_for(sop_class).is_ok()
    }

    /// Events that came since the last time. They are only read during [`Session::call`].
    pub fn events(&mut self) -> impl Iterator<Item = Event> {
        self.events.drain(..)
    }

    /// Sends a request and waits for its answer. After an error the association is of no use
    /// any more. A status that tells of a failure is no error.
    pub async fn call(&mut self, call: &Call<'_>, cancel: &CancellationToken) -> Result<Answer> {
        let context = self.assoc.context_for(call.context)?;
        self.message = self.message.checked_add(1).unwrap_or(1);
        let code = call.service.code();
        let new = call.service == Service::Create;
        let (class, instance) = match new {
            true => (elem::AFFECTED_SOP_CLASS, elem::AFFECTED_SOP_INSTANCE),
            false => (elem::REQUESTED_SOP_CLASS, elem::REQUESTED_SOP_INSTANCE),
        };
        let mut request = Command::to_be_completed(code, self.message).uid(class, call.sop_class);
        if let Some(uid) = call.sop_instance {
            request = request.uid(instance, uid);
        }
        if let Service::Action(kind) = call.service {
            request = request.u16(elem::ACTION_TYPE, kind);
        }
        if !call.attributes.is_empty() {
            request = request.tags(elem::ATTRIBUTES, call.attributes);
        }
        let encode = |data| dataset::encode(data, &context.transfer_syntax);
        let data = call.data.map(encode).transpose()?;
        if data.is_some() {
            request = request.with_data_set();
        }
        self.assoc.send_command(context.id, &request).await?;
        if let Some(data) = data {
            let (mut bytes, len) = (data.as_slice(), data.len() as u64);
            let sent = self
                .assoc
                .send_dataset(context.id, &mut bytes, len, Some(cancel));
            sent.await?;
        }
        self.answer(code, cancel).await
    }

    async fn answer(&mut self, code: u16, cancel: &CancellationToken) -> Result<Answer> {
        let mut ctl = Ctl::abort_on(cancel);
        loop {
            let next = self.assoc.recv_command(&mut ctl).await?;
            let (id, command) = next.ok_or(ProtocolError::UnexpectedPdu)?;
            let data = match command.has_data_set()? {
                false => None,
                true => {
                    let bytes = self.assoc.recv_dataset(id, MAX_ANSWER, &mut ctl).await?;
                    let syntax = &self.assoc.context(id)?.transfer_syntax;
                    Some(dataset::decode(&bytes, syntax)?)
                }
            };
            if command.command_field()? != field::N_EVENT_REPORT_RQ {
                command.expect_response(code, self.message)?;
                let instance = command.get_uid(elem::AFFECTED_SOP_INSTANCE);
                return Ok(Answer {
                    status: command.status()?,
                    sop_instance: instance.filter(|u| !u.is_empty()).map(str::to_owned),
                    data,
                });
            }
            // The peer may ask at any time, also before it answers.
            let kind = command.get_u16(elem::EVENT_TYPE);
            let kind = kind.ok_or(ProtocolError::MalformedCommand)?;
            let done = command.response(Status::SUCCESS)?;
            let done = done.u16(elem::EVENT_TYPE, kind);
            self.assoc.send_command(id, &done).await?;
            let uid = |e| command.get_uid(e).unwrap_or_default().to_owned();
            if self.events.len() == MAX_EVENTS {
                self.events.pop_front();
            }
            self.events.push_back(Event {
                sop_class: uid(elem::AFFECTED_SOP_CLASS),
                sop_instance: uid(elem::AFFECTED_SOP_INSTANCE),
                kind,
                data,
            });
        }
    }

    pub async fn release(self) {
        self.assoc.release().await;
    }

    pub async fn abort(self) {
        self.assoc.abort().await;
    }
}

/// Whether this can be an AE title: 1 to 16 letters without `\` and control characters.
pub fn is_ae_title(text: &str) -> bool {
    uid::check_ae(text).is_ok()
}
