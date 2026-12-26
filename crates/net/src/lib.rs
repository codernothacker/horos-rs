//! DICOM networking for the viewer: Verification, Storage and
//! Query/Retrieve over TCP or TLS.
//!
//! * [`DicomClient`] is the SCU side: C-ECHO, C-STORE, C-FIND, C-MOVE and C-GET.
//! * [`Session`] is the SCU side of the services with "N-", as printers want them.
//! * [`ScpServer`] is the SCP side: C-ECHO and C-STORE, driven by a
//!   [`StoreHandler`] which decides the status of every received object. With an [`Archive`]
//!   it answers C-FIND, C-MOVE and C-GET as well, Study Root and Patient Root.
//!
//! Every client operation takes a [`CancellationToken`] and is bounded by
//! [`Timeouts`]. Results carry a structured [`Status`].
//!
//! # Who the peer is
//!
//! AE titles and network addresses are passed on as they come. They help to
//! tell nodes apart and to find mistakes in the settings, but **neither is
//! authentication**: any program can claim any AE title, and addresses are
//! shared, reassigned and translated. Where it matters who is connected, use
//! TLS with client certificates ([`ClientAuth::Required`]).
//!
//! # Privacy
//!
//! Nothing in this crate logs attribute values, instance UIDs, credentials or
//! the content of PDUs, and [`Error`] never embeds them. In particular errors
//! of the `dicom-ul` crate are translated rather than wrapped, because some of
//! them print whole PDUs.

mod assoc;
mod command;
mod dataset;
mod error;
#[cfg(test)]
mod hostile_tests;
mod normalized;
mod query;
mod receive;
mod scp;
mod scu;
mod serve;
mod status;
mod store;
mod tls;
pub mod uid;

pub use dataset::read_file;
pub use error::{AbortSource, Error, ProtocolError, Rejection, Result, TimeoutKind};
pub use normalized::{Answer, Call, Event, Service, Session, is_ae_title};
pub use query::{
    FindOutcome, GetOptions, Query, QueryLevel, RetrieveOutcome, RetrieveTarget, SubOperations,
};
pub use receive::{
    AssociationEnd, AssociationEvent, AssociationEventKind, IncomingObject, ReceivedObject,
    StorageConfig, StoreHandler, StoredObject, Verdict,
};
pub use scp::{ScpConfig, ScpServer};
pub use scu::{ClientConfig, DicomClient, RemoteNode, SendAs, Timeouts};
pub use serve::{
    Archive, Caller, Files, Key, Level, Match, Question, Root, ServeLimits, Served, ServedEvent,
};
pub use status::{Status, StatusClass};
pub use store::{
    StoreItem, StoreOutcome, StoreReport, TranscodeError, TranscodeRequest, Transcoder,
};
pub use tls::{ClientAuth, TlsClient, TlsServer};
pub use tokio_util::sync::CancellationToken;
