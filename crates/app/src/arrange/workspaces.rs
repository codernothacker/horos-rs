//! Workspaces: what was open for a patient, to be opened again later.
//!
//! A workspace is a [`Session`] of one patient. The file names studies and series by their
//! UIDs, because the numbers of a library are others after its database was made again. Names
//! of patients are not in it. What cannot be found any more is left out, and said.

use crate::feature::Kind;
use crate::session::{self, Session};
use crate::settings::write_whole;
use crate::viewer::marked::Marked;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Mutex;
use viewer_library::{Error, Library, PatientDifference, SeriesId, SeriesRow, StudyId, StudyRow};

/// In the library folder.
const FILE: &str = "workspaces.json";
/// What could not be read is kept under this name.
const DAMAGED: &str = "workspaces-damaged.json";
/// Windows of these features come back.
const FEATURES: [Kind; 3] = [Kind::Mpr, Kind::Cpr, Kind::Volume3d];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace {
    pub id: u64,
    pub name: String,
    /// Seconds since 1970.
    pub saved: i64,
    /// Changes when the name, ID or birth date of the patient do.
    patient: u64,
    studies: Vec<KnownStudy>,
    series: Vec<KnownSeries>,
    /// A [`Session`].
    session: Value,
    /// Whether series follow each other in position, window, and zoom.
    pub sync: Option<[bool; 3]>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct KnownStudy {
    id: i64,
    uid: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct KnownSeries {
    id: i64,
    /// Index in the studies.
    study: usize,
    uids: Vec<String>,
    /// See [`SeriesRow::split_label`].
    part: String,
}

/// What is open, before it has a name.
#[derive(Clone, Debug)]
pub struct Draft {
    pub session: Session,
    /// The workspace is about the patient of this one.
    pub study: StudyId,
    pub sync: [bool; 3],
}

/// Ready to be shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Opened {
    pub session: Session,
    pub sync: Option<[bool; 3]>,
    /// What is not as it was, for the user. Without patient data.
    pub notes: Vec<String>,
}

/// The same on every computer and in every version.
fn check_value(study: &StudyRow) -> u64 {
    let parts = [
        &study.patient_id,
        &study.patient_name,
        &study.patient_birth_date,
    ];
    let bytes = parts.iter().flat_map(|p| p.bytes().chain([0]));
    bytes.fold(0xcbf2_9ce4_8422_2325, |sum, byte| {
        (sum ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn kind_of(name: &str) -> Option<Kind> {
    FEATURES.into_iter().find(|k| session::name(*k) == name)
}

/// The part of a saved window that has its number and its series.
fn planes(window: &Value) -> &Value {
    match window.get("planes") {
        Some(planes) => planes,
        None => window,
    }
}

/// The series of the library that a number in a view stands for.
fn real(id: i64) -> Option<i64> {
    match Marked::of(SeriesId(id)) {
        Some((_, within)) => within.map(|s| s.0),
        None => Some(id),
    }
}

/// All numbers of series in a saved view or window.
fn series_in(value: &Value, found: &mut BTreeSet<i64>) {
    match value {
        Value::Object(fields) => {
            for (name, value) in fields {
                match value {
                    Value::Number(n) if name == "series" => {
                        found.extend(n.as_i64().and_then(real));
                    }
                    Value::Array(some) if name == "series" => {
                        found.extend(some.iter().filter_map(Value::as_i64).filter_map(real));
                    }
                    value => series_in(value, found),
                }
            }
        }
        Value::Array(all) => all.iter().for_each(|v| series_in(v, found)),
        _ => {}
    }
}

/// Puts the numbers of today into a saved view or window. What needs a series that is gone
/// becomes null. False when that is `value` itself.
fn renumber(value: &mut Value, now: &BTreeMap<i64, i64>) -> bool {
    let other = |id: i64| -> Option<i64> {
        match Marked::of(SeriesId(id)) {
            Some((marked, None)) => Some(marked.id(None).0),
            Some((marked, Some(within))) => {
                let within = now.get(&within.0)?;
                Some(marked.id(Some(SeriesId(*within))).0)
            }
            None => now.get(&id).copied(),
        }
    };
    match value {
        Value::Object(fields) => {
            for (name, value) in fields {
                let ids = match value {
                    Value::Number(_) if name == "series" => std::slice::from_mut(value),
                    Value::Array(some) if name == "series" => some.as_mut_slice(),
                    value => {
                        if !renumber(value, now) {
                            *value = Value::Null;
                        }
                        continue;
                    }
                };
                for id in ids {
                    match id.as_i64().and_then(other) {
                        Some(new) => *id = json!(new),
                        None => return false,
                    }
                }
            }
        }
        Value::Array(all) => {
            for value in all {
                if !renumber(value, now) {
                    *value = Value::Null;
                }
            }
        }
        _ => {}
    }
    true
}

impl Workspace {
    /// Reads the library. Also returns how many open studies and windows are not of the
    /// patient and were left out.
    pub fn new(library: &Library, draft: &Draft, name: &str) -> Result<(Self, usize), String> {
        let failed = |e: Error| e.to_string();
        let study = library.study(draft.study).map_err(failed)?;
        let study = study.ok_or("the study is not in the library any more")?;
        let mut rows = vec![study.clone()];
        let of_patient = library.studies_of_patient(study.id).map_err(failed)?;
        rows.extend(
            of_patient
                .into_iter()
                .filter(|s| s.id != study.id && !PatientDifference::between(&study, s).any()),
        );
        let mut series: Vec<KnownSeries> = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            for s in library.series(row.id).map_err(failed)? {
                series.push(KnownSeries {
                    id: s.id.0,
                    study: i,
                    uids: s.series_instance_uids,
                    part: s.split_label,
                });
            }
        }
        let mut left_out = 0;
        let mut session = draft.session.clone();
        session.import_stopped = false;
        for open in &mut session.studies {
            let known = open
                .view
                .study()
                .is_some_and(|id| rows.iter().any(|r| r.id == id));
            if !known {
                // The others count by their place.
                *open = Default::default();
                left_out += 1;
            }
        }
        let is_known = |window: &Value| {
            let id = planes(window)["series"].as_i64();
            id.is_some_and(|id| series.iter().any(|s| s.id == id))
        };
        session.features.retain(|name, _| kind_of(name).is_some());
        for windows in session.features.values_mut() {
            if let Some(windows) = windows.as_array_mut() {
                let before = windows.len();
                windows.retain(is_known);
                left_out += before - windows.len();
            }
        }
        forget_tabs(&mut session);
        let session = serde_json::to_value(session).map_err(|e| e.to_string())?;
        let mut used = BTreeSet::new();
        series_in(&session, &mut used);
        series.retain(|s| used.contains(&s.id));
        // Not the other studies of the patient. The first one says who that is.
        let open: Vec<StudyId> = draft
            .session
            .studies
            .iter()
            .filter_map(|s| s.view.study())
            .collect();
        let is_used: Vec<bool> = (rows.iter().enumerate())
            .map(|(i, r)| i == 0 || open.contains(&r.id) || series.iter().any(|s| s.study == i))
            .collect();
        for s in &mut series {
            s.study = is_used[..s.study].iter().filter(|u| **u).count();
        }
        let mut is_used = is_used.into_iter();
        rows.retain(|_| is_used.next() == Some(true));
        let known = |row: &StudyRow| KnownStudy {
            id: row.id.0,
            uid: row.study_instance_uid.clone(),
        };
        let workspace = Self {
            id: 0,
            name: name.trim().to_owned(),
            saved: chrono::Utc::now().timestamp(),
            patient: check_value(&study),
            studies: rows.iter().map(known).collect(),
            series,
            session,
            sync: Some(draft.sync),
        };
        Ok((workspace, left_out))
    }

    /// Studies and windows with images.
    pub fn counts(&self) -> [usize; 2] {
        let some = |v: &&Value| v["view"]["version"] != json!(0);
        let studies = self.session["studies"].as_array();
        let windows = self.session["features"].as_object();
        let windows = windows.into_iter().flat_map(|f| f.values());
        [
            studies.map_or(0, |s| s.iter().filter(some).count()),
            windows.filter_map(|w| Some(w.as_array()?.len())).sum(),
        ]
    }

    /// Where its studies are now. The first one that is found says who the patient is; a study
    /// of somebody else is not taken, whatever the file says.
    fn find(&self, library: &Library) -> Result<Vec<Option<StudyRow>>, Error> {
        let mut patient: Option<StudyRow> = None;
        let mut found = Vec::new();
        for known in &self.studies {
            let as_before = library.study(StudyId(known.id))?;
            let as_before = as_before.filter(|row| row.study_instance_uid == known.uid);
            let row = match (&known.uid, as_before) {
                (Some(_), Some(row)) => Some(row),
                // Only the number speaks for it, and that can be another study by now.
                (None, row) => row.filter(|r| check_value(r) == self.patient),
                (Some(uid), None) => {
                    let all = library.studies_by_study_instance_uid(uid)?;
                    let same = all.iter().find(|r| check_value(r) == self.patient);
                    match all.as_slice() {
                        [one] => Some(one.clone()),
                        _ => same.cloned(),
                    }
                }
            };
            let row = row.filter(|row| {
                let first = patient.as_ref();
                first.is_none_or(|p| p.id == row.id || !PatientDifference::between(p, row).any())
            });
            if patient.is_none() {
                patient.clone_from(&row);
            }
            found.push(row);
        }
        Ok(found)
    }

    /// Whose it is. None when none of its studies is in the library.
    pub fn patient(&self, library: &Library) -> Option<StudyRow> {
        self.find(library).ok()?.into_iter().flatten().next()
    }

    /// Reads the library.
    pub fn open(&self, library: &Library) -> Result<Opened, String> {
        let failed = |e: Error| format!("The library cannot be read: {e}");
        let studies = self.find(library).map_err(failed)?;
        let Some(first) = studies.iter().flatten().next() else {
            return Err("The studies of this workspace are not in the library any more.".into());
        };
        let mut notes = Vec::new();
        if check_value(first) != self.patient {
            notes.push(
                "The name, ID or birth date of the patient was changed after the workspace was \
                 saved. Check that it is the right patient."
                    .to_owned(),
            );
        }
        let mut rows: Vec<Vec<SeriesRow>> = Vec::new();
        for study in &studies {
            rows.push(match study {
                Some(study) => library.series(study.id).map_err(failed)?,
                None => Vec::new(),
            });
        }
        let none = Vec::new();
        let place = |s: &KnownSeries| {
            let rows = rows.get(s.study).unwrap_or(&none);
            let same = |r: &&SeriesRow| r.series_instance_uids == s.uids && r.split_label == s.part;
            let as_before = rows.iter().filter(same).find(|r| r.id.0 == s.id);
            // Series that were joined, or images that came later.
            let near = |r: &&SeriesRow| {
                r.split_label == s.part && r.series_instance_uids.iter().any(|u| s.uids.contains(u))
            };
            let row = as_before
                .or_else(|| rows.iter().find(same).filter(|_| !s.uids.is_empty()))
                .or_else(|| rows.iter().find(near));
            row.map(|r| (s.id, r.id.0))
        };
        let now: BTreeMap<i64, i64> = self.series.iter().filter_map(place).collect();
        let same_numbers = now.iter().all(|(old, new)| old == new);
        // Whatever the file says, it has the usual form from here on.
        let form = Session::deserialize(&self.session).and_then(serde_json::to_value);
        let mut session = form.map_err(|_| "This workspace cannot be read.")?;
        let gone = |s: &&KnownSeries| {
            !now.contains_key(&s.id) && studies.get(s.study).is_some_and(Option::is_some)
        };
        let lost = self.series.iter().filter(gone).count();
        let old: BTreeMap<i64, Option<i64>> = (self.studies.iter())
            .zip(&studies)
            .map(|(known, row)| (known.id, row.as_ref().map(|r| r.id.0)))
            .collect();
        let mut missing = 0;
        for open in session["studies"].as_array_mut().into_iter().flatten() {
            let view = &mut open["view"];
            let id = view["study"].as_i64();
            match id.and_then(|id| old.get(&id).copied().flatten()) {
                Some(new) => {
                    view["study"] = json!(new);
                    if !same_numbers {
                        // They name images by number as well.
                        for tile in view["tiles"].as_array_mut().into_iter().flatten() {
                            let changes = &tile["changes"];
                            if !changes["mask"].is_null() || !changes["filter_only"].is_null() {
                                (tile["changes"], tile["window"]) = Default::default();
                            }
                        }
                    }
                    renumber(&mut view["tiles"], &now);
                }
                None => {
                    missing += usize::from(view["version"] != json!(0));
                    *view = json!({ "version": 0 });
                }
            }
        }
        if !renumber(&mut session["pairs"], &now) {
            session["pairs"] = json!([]);
        }
        for windows in session["features"].as_object_mut().into_iter().flatten() {
            if let Some(windows) = windows.1.as_array_mut() {
                windows.retain_mut(|w| {
                    let id = planes(w)["series"].as_i64();
                    id.is_some_and(|id| now.contains_key(&id)) && renumber(w, &now)
                });
            }
        }
        let session = Session::deserialize(&session);
        let mut session: Session = session.map_err(|_| "This workspace cannot be read.")?;
        forget_tabs(&mut session);
        let live = |i: usize| match session.studies.get(i) {
            Some(open) => open.view.study().is_some(),
            None => {
                let tab = session.tabs.get(i - session.studies.len());
                tab.is_some_and(|t| t.tab().is_some())
            }
        };
        let all = session.studies.len() + session.tabs.len();
        let front = session.front.filter(|i| live(*i));
        session.front = front.or_else(|| (0..all).find(|i| live(*i)));
        if session.front.is_none() {
            return Err("Nothing of this workspace can be shown any more.".into());
        }
        if missing > 0 {
            notes.push(format!(
                "{} not in the library any more, or not of this patient, and left out.",
                counted(missing, "One study is", "studies are")
            ));
        }
        if lost > 0 {
            let text = counted(lost, "One series is", "series are");
            notes.push(format!("{text} not there any more."));
        }
        Ok(Opened {
            session,
            sync: self.sync,
            notes,
        })
    }
}

fn counted(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        one.to_owned()
    } else {
        format!("{n} {many}")
    }
}

/// Tabs without a window become places that nothing is in.
fn forget_tabs(session: &mut Session) {
    let features = &session.features;
    for tab in &mut session.tabs {
        let windows = kind_of(&tab.feature).and_then(|_| features.get(&tab.feature)?.as_array());
        let mut windows = windows.into_iter().flatten();
        if !windows.any(|w| planes(w)["tab"].as_u64() == Some(tab.number.into())) {
            *tab = Default::default();
        }
    }
}

// The file

/// What the file holds, and how much of it cannot be read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kept {
    pub all: Vec<Workspace>,
    /// Entries of another version, or damage. They stay in the file.
    pub strange: Vec<Value>,
    /// The whole file is damage.
    pub damaged: bool,
}

/// Reading, changing and writing is one step.
static ONE: Mutex<()> = Mutex::new(());

pub fn read(folder: &Path) -> Result<Kept, String> {
    let text = match std::fs::read(folder.join(FILE)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Kept::default()),
        Err(e) => return Err(format!("The workspaces cannot be read: {}", e.kind())),
    };
    let mut kept = Kept::default();
    let Ok(Value::Array(all)) = serde_json::from_slice(&text) else {
        kept.damaged = true;
        return Ok(kept);
    };
    for value in all {
        match Workspace::deserialize(&value) {
            Ok(w) if w.id > 0 && !kept.all.iter().any(|k| k.id == w.id) => kept.all.push(w),
            _ => kept.strange.push(value),
        }
    }
    Ok(kept)
}

/// Changes the file, and returns what is in it then.
pub fn change(folder: &Path, work: impl FnOnce(&mut Vec<Workspace>)) -> Result<Kept, String> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut kept = read(folder)?;
    let file = folder.join(FILE);
    let failed = |e: std::io::Error| format!("The workspaces cannot be saved: {}", e.kind());
    if std::mem::take(&mut kept.damaged) {
        std::fs::rename(&file, folder.join(DAMAGED)).map_err(failed)?;
    }
    work(&mut kept.all);
    for i in 0..kept.all.len() {
        if kept.all[i].id == 0 {
            kept.all[i].id = kept.all.iter().map(|w| w.id).max().unwrap_or(0) + 1;
        }
    }
    let good = kept.all.iter().filter_map(|w| serde_json::to_value(w).ok());
    let all: Vec<Value> = good.chain(kept.strange.iter().cloned()).collect();
    let text = serde_json::to_vec_pretty(&all).map_err(|e| e.to_string())?;
    write_whole(&file, &text).map_err(failed)?;
    Ok(kept)
}

#[cfg(test)]
mod tests;
