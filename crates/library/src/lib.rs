//! Local database, import pipeline and albums. No UI.
//!
//! Everything goes through [`Library`], which is cheap to clone and can be
//! used from any thread. Calls block; imports run on their own threads and
//! report through a channel.
//!
//! ```no_run
//! use viewer_library::{ImportEvent, ImportOptions, Library, StudyQuery};
//!
//! # fn main() -> viewer_library::Result<()> {
//! let library = Library::open(r"C:\Images\Library")?;
//! let job = library.import(vec![r"D:\".into()], ImportOptions::default())?;
//! for event in &job.events {
//!     if let ImportEvent::Progress { found, done, .. } = event {
//!         println!("{done} of {found}");
//!     }
//! }
//! let page = library.studies(&StudyQuery { limit: Some(100), ..Default::default() })?;
//! for study in &page.rows {
//!     for series in library.series(study.id)? {
//!         let _frames = library.frames(series.id)?;
//!     }
//! }
//! # Ok(())
//! # }
//! ```

mod annotate;
mod backup;
mod clean;
mod comment;
mod compare;
mod conflict;
mod content;
mod earlier;
mod error;
mod filter;
mod fs;
pub mod grouping;
mod health;
mod import;
mod inner;
mod library;
mod measure;
mod merge;
mod model;
mod objects;
mod parse;
mod person;
mod pipeline;
mod rebuild;
mod recode;
mod schema;
mod search;
mod sound;
mod store;
mod table;
#[cfg(test)]
mod tests;
mod text;
mod thumbs;
mod whole;

pub use backup::{BackedUp, Upgraded};
pub use clean::{AutocleanPolicy, CleanCandidate, CleanReason, CleanReport};
pub use comment::{CommentRule, FieldTag};
pub use earlier::PatientDifference;
pub use error::{Error, Result};
pub use filter::{DateRange, StudyFilter, StudyPage, StudyQuery, StudySort};
pub use health::Loss;
pub use import::{
    FileIssue, FileProblem, ImportEvent, ImportJob, ImportMode, ImportOptions, ImportSummary, MADE,
    Received, StopReason, WatchOptions,
};
pub use inner::{FilesHeld, questions_of_this_thread};
pub use library::Library;
pub use model::*;
pub use objects::ObjectRow;
pub use rebuild::Rebuilt;
pub use recode::{LeftAlone, RecodeReport, RecodeStopped, Recoder};
pub use table::{Separator, table_row};
pub use text::file_name;
pub use thumbs::{NoPicture, SeriesContent, Videos};
pub use whole::write_whole;

/// How a name is written, the same in the whole program.
pub use viewer_types::person_name as display_name;
