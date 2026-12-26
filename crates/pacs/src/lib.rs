//! The PACS side of the viewer without any user interface: nodes, a listener
//! that stores into the library, query and retrieve, a persistent send queue,
//! routing rules, answers to the searches and retrieves of nodes, and an
//! activity log.
//!
//! [`PacsService`] owns its threads. Its methods return at once or after short
//! database work; what takes longer reports through channels. No method needs
//! an async runtime.
//!
//! ```no_run
//! use viewer_library::Library;
//! use viewer_pacs::{PacsService, StudySearch};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let library = Library::open(r"C:\Images\Library")?;
//! let service = PacsService::open(library)?;
//! let nodes: Vec<_> = service.nodes()?.iter().map(|n| n.id).collect();
//! let search = StudySearch { patient_name: "doe".into(), ..Default::default() };
//! let query = service.query(&nodes, &search)?;
//! for event in &query.events {
//!     // Rows of every node as they arrive. The channel closes at the end.
//! }
//! service.shutdown();
//! # Ok(())
//! # }
//! ```
//!
//! # What the application has to do
//!
//! * Run [`viewer_library::Library::watch_incoming`] with a settle time of a
//!   second or more. It imports objects that a crash left in the incoming
//!   folder.
//! * Report imported studies, including those of that watch, with
//!   [`PacsService::note_imported`], so that routing rules see them.
//!
//! # Privacy
//!
//! Patient names, ids, UIDs and file names are never in the activity log, in
//! errors, in `Debug` output or in tracing output. `pacs.sqlite` does hold the
//! UIDs of received and routed objects, like the library database next to it.

mod answer;
mod auto;
mod compress;
mod condition;
mod content;
mod db;
mod error;
mod listener;
mod matching;
mod model;
mod net;
mod node_file;
mod patient;
mod query;
mod receive;
mod retrieve;
mod route;
mod saved;
mod secret;
mod send;
mod service;
#[cfg(test)]
mod tests;
mod transcode;
mod values;
mod wado;

pub use auto::{AutoConfig, AutoNode, AutoSearch, AutoState, AutoStudy, Earlier, Found};
pub use condition::{Born, Condition, OwnKey};
pub use content::{Content, Contents};
pub use error::{Error, Reason, Result};
pub use model::*;
pub use node_file::{MOST_BYTES as MOST_LIST_BYTES, NodeList, read_nodes, write_nodes};
pub use patient::{Agreement, Copies, Filed, PatientKey, PatientMatch};
pub use query::{
    LocalCopy, QueryEnd, QueryEvent, QueryJob, SeriesResult, StudyResult, StudySearch,
};
pub use retrieve::{
    RetrieveCounts, RetrieveEnd, RetrieveEvent, RetrieveJob, RetrieveReport, RetrieveRequest,
};
pub use saved::SavedSearch;
pub use secret::Secret;
pub use service::PacsService;
pub use transcode::uncompressed;
