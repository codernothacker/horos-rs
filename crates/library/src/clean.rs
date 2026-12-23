//! Which studies could be deleted to save space.

use crate::model::{StudyId, UnixTime};

/// Rules as in Horos, but nothing is ever deleted by itself.
///
/// Studies that are locked, in a manual album, or added in the last seven
/// days are never proposed. The date rules look at all studies of a patient
/// together, so a recent examination protects the older ones.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutocleanPolicy {
    /// Propose when the last examination is older than this. When both day
    /// limits are set, both have to hold.
    pub study_older_than_days: Option<u32>,
    /// Propose when last opened, or else added, longer ago than this.
    pub unopened_for_days: Option<u32>,
    /// Propose the longest unopened studies until this much would be free.
    pub min_free_bytes: Option<u64>,
    /// Spare studies with a comment. On by default.
    pub keep_commented: bool,
}

impl Default for AutocleanPolicy {
    /// Proposes nothing.
    fn default() -> Self {
        Self {
            study_older_than_days: None,
            unopened_for_days: None,
            min_free_bytes: None,
            keep_commented: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CleanReason {
    Age,
    FreeSpace,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CleanCandidate {
    pub study: StudyId,
    pub reason: CleanReason,
    /// Space that deleting it would free. 0 for files indexed in place.
    pub bytes: u64,
    /// Last opened, or else added.
    pub last_used: UnixTime,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CleanReport {
    pub deleted: crate::DeleteReport,
    /// Locked or put into an album since they were proposed, or gone.
    pub skipped: Vec<StudyId>,
}
