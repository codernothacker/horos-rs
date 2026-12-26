//! Search conditions of the study list and of smart albums.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::model::{AlbumId, StudyId, StudyRow, StudyStatus};

/// Conditions that all have to hold. The default matches every study.
///
/// Text is compared without case, accents and character width. It is split
/// into words; every word has to occur, in any order and at any place, so
/// `john doe` finds `Doe^John`. Blank text is no condition.
///
/// Smart albums store this as JSON. Fields may be added later, always with a
/// default; an unknown field makes the album [`crate::AlbumKind::Unreadable`]
/// and never widens it.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StudyFilter {
    /// Each word may be in any of the text fields below.
    pub text: String,
    pub patient_name: String,
    pub patient_id: String,
    pub accession_number: String,
    pub description: String,
    pub comment: String,
    /// Any of these, such as `CT`. Empty for all.
    pub modalities: Vec<String>,
    pub study_date: Option<DateRange>,
    pub added_within_days: Option<u32>,
    pub opened_within_days: Option<u32>,
    /// Not written without a value, so that older versions can read the album.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added_within_hours: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opened_within_hours: Option<u32>,
    /// Any of these. Empty for all.
    pub statuses: Vec<StudyStatus>,
    pub has_comment: Option<bool>,
    pub has_key_images: Option<bool>,
    pub locked: Option<bool>,
    /// Finds patient names as well that sound like the words, for the text and for the name.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sounds_alike: bool,
    /// Each word of the text may also be in the names of the physicians, the institution, the
    /// Study ID or the other comments, or be one of the modalities. Without it, so that albums
    /// of before do not find more than they did, only in the text fields above.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub all_texts: bool,
}

impl fmt::Debug for StudyFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StudyFilter { .. }")
    }
}

/// Study dates are local dates. Studies without a date never match.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DateRange {
    /// `YYYYMMDD`, both ends included. `None` leaves an end open.
    Between {
        from: Option<String>,
        to: Option<String>,
    },
    /// 0 is today, 1 is yesterday and today.
    LastDays(u32),
    /// As `LastDays`, but dates in the future match as well. 0 is today and later.
    SinceDays(u32),
    /// This day alone. 1 is yesterday.
    DaysAgo(u32),
    /// By date and time; a study without a time counts from the beginning of its day. Dates in
    /// the future match as well.
    LastHours(u32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudySort {
    PatientName,
    PatientId,
    BirthDate,
    #[default]
    StudyDate,
    Description,
    Modality,
    AccessionNumber,
    Status,
    Comment,
    DateAdded,
    DateOpened,
    ImageCount,
    SeriesCount,
    Locked,
    ReferringPhysician,
    Institution,
    PerformingPhysician,
    /// The Study ID of the files.
    StudyId,
    Comment2,
    Comment3,
    Comment4,
    /// By the names of the albums.
    Albums,
}

/// One page of the study list.
#[derive(Clone, Debug, PartialEq)]
pub struct StudyQuery {
    pub filter: StudyFilter,
    /// Only studies of this album; the filter applies as well.
    pub album: Option<AlbumId>,
    /// Only these studies, or those that they are shown in; the rest applies as well.
    pub only: Option<Vec<StudyId>>,
    pub sort: StudySort,
    /// Studies without a value come last either way.
    pub descending: bool,
    pub offset: u32,
    /// `None` for all.
    pub limit: Option<u32>,
    /// Of each patient only the latest study among those that match. Studies that name nobody
    /// all stay, as nobody knows whose they are.
    pub one_of_each_patient: bool,
    /// Every study for itself, also those that are shown in another one, see
    /// [`crate::Library::merge_studies`]. For looking up what the files say, for example to
    /// answer another program.
    pub separate: bool,
}

impl Default for StudyQuery {
    /// Every study, latest first.
    fn default() -> Self {
        Self {
            filter: StudyFilter::default(),
            album: None,
            only: None,
            sort: StudySort::default(),
            descending: true,
            offset: 0,
            limit: None,
            one_of_each_patient: false,
            separate: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StudyPage {
    pub rows: Vec<StudyRow>,
    /// Number of matching studies on all pages.
    pub total: u32,
}
