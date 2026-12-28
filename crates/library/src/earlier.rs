//! Two studies to compare: which earlier ones there are, and whether they belong to one patient.

use std::collections::HashSet;

use rusqlite::{Connection, params};

use crate::error::Result;
use crate::model::{StudyId, StudyRow};
use crate::text::{fold, fold_words};
use crate::{merge, search};

/// Objects that come with images of any kind, so they say nothing about the study.
const COMPANIONS: [&str; 10] = [
    "AU", "DOC", "KO", "OT", "PR", "REG", "RTDOSE", "RTSTRUCT", "SEG", "SR",
];

/// What speaks against one patient. A value that is missing on one side differs, and no patient
/// ID at all proves nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PatientDifference {
    pub id: bool,
    pub name: bool,
    pub birth_date: bool,
}

impl PatientDifference {
    /// Compared without case, accents and width. Of a name only the first group counts.
    pub fn between(a: &StudyRow, b: &StudyRow) -> Self {
        let id = |s: &StudyRow| {
            let folded = fold(&s.patient_id);
            folded.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        let name = |s: &StudyRow| {
            let name = s.patient_name.replace('-', " ");
            fold_words(&crate::display_name(&name))
        };
        Self {
            id: id(a) != id(b) || id(a).is_empty(),
            name: name(a) != name(b),
            birth_date: a.patient_birth_date != b.patient_birth_date,
        }
    }

    pub fn any(self) -> bool {
        self != Self::default()
    }

    /// Whether everything in here is in `known` too.
    pub fn is_within(self, known: Self) -> bool {
        (known.id || !self.id)
            && (known.name || !self.name)
            && (known.birth_date || !self.birth_date)
    }
}

/// The patients that count as that of the study `q`: with the same ID, or joined by the user.
/// One rule for all that offers studies of one patient to be compared.
macro_rules! same_patient {
    () => {
        "(SELECT id FROM patient WHERE id_fold = q.id_fold AND trim(q.id_fold) <> ''
          UNION SELECT id FROM patient WHERE person = q.person)"
    };
}

/// See [`crate::Library::earlier_studies`].
pub(crate) fn earlier(db: &Connection, study: StudyId, limit: usize) -> Result<Vec<StudyRow>> {
    let sql = concat!(
        "SELECT s.id FROM study s JOIN patient p ON p.id = s.patient, study t
            JOIN patient q ON q.id = t.patient
         WHERE t.id = ?1 AND p.id IN ",
        same_patient!(),
        " AND s.id <> t.id AND s.date <> '' AND t.date <> ''
            AND (s.date < t.date
                OR (s.date = t.date AND s.time <> '' AND s.time < t.time))
         ORDER BY s.date DESC, s.time DESC, s.id DESC"
    );
    let Some(this) = search::study(db, study)? else {
        return Ok(Vec::new());
    };
    let same_kind = |other: &StudyRow| {
        let mut kinds = other.modalities.iter();
        kinds.any(|m| this.modalities.contains(m) && !COMPANIONS.contains(&m.as_str()))
    };
    as_shown(db, sql, study, limit, same_kind)
}

/// See [`crate::Library::other_studies`].
pub(crate) fn others(db: &Connection, study: StudyId, limit: usize) -> Result<Vec<StudyRow>> {
    let sql = concat!(
        "SELECT s.id FROM study t JOIN patient q ON q.id = t.patient, study s
         WHERE t.id = ?1 AND s.id <> t.id AND s.patient IN ",
        same_patient!(),
        " ORDER BY s.date DESC, s.time DESC, s.id DESC"
    );
    let mut rows = as_shown(db, sql, study, limit, |_| true)?;
    // Of merged ones another part may have been the newest.
    let when = |s: &StudyRow| (s.study_date.clone(), s.study_time.clone(), s.id.0);
    rows.sort_by_cached_key(|s| std::cmp::Reverse(when(s)));
    Ok(rows)
}

/// The studies that `sql` finds for this one. Merged ones once, as they are shown, and not
/// those that this one is shown with.
fn as_shown(
    db: &Connection,
    sql: &str,
    study: StudyId,
    limit: usize,
    wanted: impl Fn(&StudyRow) -> bool,
) -> Result<Vec<StudyRow>> {
    let mut query = db.prepare_cached(sql)?;
    let ids = query.query_map(params![study], |r| r.get(0))?;
    let ids: Vec<StudyId> = ids.collect::<rusqlite::Result<_>>()?;
    let mut rows = Vec::new();
    let mut seen = HashSet::from([merge::shown(db, study)?]);
    for id in ids {
        if rows.len() >= limit {
            break;
        }
        let root = merge::shown(db, id)?;
        if !seen.insert(root) {
            continue;
        }
        let id = root.unwrap_or(id);
        rows.extend(search::study(db, id)?.filter(&wanted));
    }
    Ok(rows)
}
