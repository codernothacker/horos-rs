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
mod model;
mod parse;
mod pipeline;
mod rebuild;
mod schema;
mod search;
mod store;
#[cfg(test)]
mod tests;
mod text;
mod thumbs;

pub use backup::{BackedUp, Upgraded};
pub use clean::{AutocleanPolicy, CleanCandidate, CleanReason, CleanReport};
pub use earlier::PatientDifference;
pub use error::{Error, Result};
pub use filter::{DateRange, StudyFilter, StudyPage, StudyQuery, StudySort};
pub use health::Loss;
pub use import::{
    FileIssue, FileProblem, ImportEvent, ImportJob, ImportMode, ImportOptions, ImportSummary,
    Received, StopReason, WatchOptions,
};
pub use library::Library;
pub use model::*;
pub use rebuild::Rebuilt;
pub use text::file_name;
pub use thumbs::{NoPicture, SeriesContent, Videos};

/// `Family^Given^Middle^Prefix^Suffix=Ideographic=Phonetic` as
/// `Family Given Middle Prefix Suffix`, like Horos. The first group that is
/// not blank is used.
pub fn display_name(patient_name: &str) -> String {
    patient_name
        .split('=')
        .map(|group| {
            let parts = group.split(['^', ' ']).filter(|p| !p.is_empty());
            parts.collect::<Vec<_>>().join(" ")
        })
        .find(|group| !group.is_empty())
        .unwrap_or_default()
}
