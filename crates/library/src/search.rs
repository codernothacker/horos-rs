//! The study list as SQL.
//!
//! The shape of the query follows Ruthos64
//! (https://github.com/Ruthos/Ruthos64), commit
//! 2f9aaa5f5406aaca946a7130a56982a9808f4305, crates/ruthos-core/src/db.rs,
//! Copyright The Ruthos contributors, LGPL-3.0-only. Changed: folded text,
//! more conditions, paging with a total, and stored smart filters.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, Row, params_from_iter};

use crate::error::Result;
use crate::filter::{DateRange, StudyFilter, StudyPage, StudyQuery, StudySort};
use crate::model::*;
use crate::text::{date, fold_words};
use crate::{merge, person, sound};

/// Of a study `s`, see `StudyRow::date_added`.
const ADDED: &str = "ifnull(s.original_added, s.date_added)";

/// Horos has four comments. The others came here as notes, see `Library::set_note`. Of merged
/// studies only those of the first, so written in another way than what `of_all` looks for.
const MORE_COMMENTS: [&str; 3] = [
    "ifnull((SELECT text FROM study_note WHERE s.id = study AND title = 'Comment 2'
        ORDER BY id LIMIT 1), '')",
    "ifnull((SELECT text FROM study_note WHERE s.id = study AND title = 'Comment 3'
        ORDER BY id LIMIT 1), '')",
    "ifnull((SELECT text FROM study_note WHERE s.id = study AND title = 'Comment 4'
        ORDER BY id LIMIT 1), '')",
];

/// What a word of a search may be in as well, see `StudyFilter::all_texts`. The costly ones last.
const MORE_TEXTS: &[fn(&str) -> String] = &[
    // Only the whole word, or the letter C would find every CT.
    |arg| format!("instr(s.modalities, '\\' || upper({arg}) || '\\') > 0"),
    |arg| format!("holds(s.referring, {arg})"),
    |arg| format!("holds(s.performing, {arg})"),
    |arg| format!("holds(s.institution, {arg})"),
    |arg| format!("holds(s.study_id, {arg})"),
    |arg| {
        format!(
            "EXISTS (SELECT 1 FROM study_note n WHERE n.study = s.id
                AND n.title IN ('Comment 2', 'Comment 3', 'Comment 4') AND holds(n.text, {arg}))"
        )
    },
];

/// Those that the study was put into by hand, by name.
const ALBUMS: &str = "ifnull((SELECT group_concat(name, ', ') FROM
    (SELECT DISTINCT a.name AS name FROM album_study m JOIN album a ON a.id = m.album
     WHERE m.study = s.id AND a.filter IS NULL ORDER BY a.name COLLATE NOCASE)), '')";

/// The study `s` and what is merged into it, see merge.rs.
const MEMBERS: &str = "IN (SELECT m.id FROM study m WHERE m.id = s.id OR m.merged_root = s.id)";

/// An expression about the images and the like of a study, for all that is shown in it.
fn of_all(sql: &str) -> String {
    sql.replace("study = s.id", &format!("study {MEMBERS}"))
}

struct Conditions {
    /// About one study.
    sql: Vec<String>,
    /// About what is shown, which can be several studies.
    shown: Vec<String>,
    args: Vec<Value>,
    one_of_each_patient: bool,
    /// Whether there are merged studies, and they are to be shown as one.
    merged: bool,
}

impl Conditions {
    fn new(db: &Connection, one_of_each_patient: bool, separate: bool) -> Result<Self> {
        Ok(Self {
            sql: Vec::new(),
            shown: Vec::new(),
            args: Vec::new(),
            one_of_each_patient,
            merged: !separate && merge::any(db)?,
        })
    }

    /// What was asked for until now has to be true of one and the same study, which can be any
    /// of those that are shown as one.
    fn end_group(&mut self) {
        if self.merged && !self.sql.is_empty() {
            let sql = self.sql.join(" AND ");
            self.shown.push(format!(
                "s.id IN (SELECT ifnull(s.merged_root, s.id) FROM study s
                    JOIN patient p ON p.id = s.patient WHERE {sql})"
            ));
        } else {
            self.shown.append(&mut self.sql);
        }
        self.sql.clear();
    }

    /// Add an argument and return its placeholder.
    fn arg(&mut self, value: impl Into<Value>) -> String {
        self.args.push(value.into());
        format!("?{}", self.args.len())
    }

    /// `more` makes other conditions of the argument for a word.
    fn words(
        &mut self,
        text: &str,
        columns: &[&str],
        sounds: Option<&str>,
        more: &[fn(&str) -> String],
    ) {
        for word in fold_words(text).split(' ').filter(|w| !w.is_empty()) {
            let arg = self.arg(word.to_owned());
            let mut any: Vec<_> = columns
                .iter()
                .map(|c| format!("instr({c}, {arg}) > 0"))
                .collect();
            if let (Some(name), Some(code)) = (sounds, sound::code(word)) {
                let arg = self.arg(code);
                any.push(format!("sounds_like({name}, {arg})"));
            }
            any.extend(more.iter().map(|m| m(&arg)));
            self.sql.push(format!("({})", any.join(" OR ")));
        }
    }

    /// The condition is about `m`. It is true when it is for any that are shown as one.
    fn flag(&mut self, wanted: Option<bool>, condition: &str) {
        let one = if self.merged { MEMBERS } else { "= s.id" };
        let sql = format!("EXISTS (SELECT 1 FROM study m WHERE m.id {one} AND {condition})");
        match wanted {
            Some(true) => self.shown.push(sql),
            Some(false) => self.shown.push(format!("NOT {sql}")),
            None => {}
        }
    }

    fn filter(&mut self, f: &StudyFilter, now: UnixTime) {
        const NAME: &str = "p.name_fold";
        const ID: &str = "p.id_fold";
        const ACCESSION: &str = "s.accession_fold";
        const DESCRIPTION: &str = "s.description_fold";
        const COMMENT: &str = "s.comment_fold";
        let sounds = f.sounds_alike.then_some(NAME);
        self.words(
            &f.text,
            &[NAME, ID, ACCESSION, DESCRIPTION, COMMENT],
            sounds,
            if f.all_texts { MORE_TEXTS } else { &[] },
        );
        self.words(&f.patient_name, &[NAME], sounds, &[]);
        self.words(&f.patient_id, &[ID], None, &[]);
        self.words(&f.accession_number, &[ACCESSION], None, &[]);
        self.words(&f.description, &[DESCRIPTION], None, &[]);
        self.words(&f.comment, &[COMMENT], None, &[]);
        if !f.modalities.is_empty() {
            let any: Vec<_> = f
                .modalities
                .iter()
                .map(|m| {
                    let arg = self.arg(format!("\\{}\\", m.trim().to_uppercase()));
                    format!("instr(s.modalities, {arg}) > 0")
                })
                .collect();
            self.sql.push(format!("({})", any.join(" OR ")));
        }
        match &f.study_date {
            Some(DateRange::Between { from, to }) => {
                self.sql.push("s.date <> ''".into());
                for (end, op) in [(from, ">="), (to, "<=")] {
                    if let Some(end) = end {
                        // An invalid date matches nothing rather than all.
                        let arg = self.arg(date(end));
                        self.sql
                            .push(format!("({arg} <> '' AND s.date {op} {arg})"));
                    }
                }
            }
            Some(DateRange::LastDays(days)) => {
                let arg = self.arg(format!("-{days} days"));
                self.sql.push(format!(
                    "s.date BETWEEN strftime('%Y%m%d', 'now', 'localtime', {arg})
                     AND strftime('%Y%m%d', 'now', 'localtime')"
                ));
            }
            Some(DateRange::SinceDays(days)) => {
                let arg = self.arg(format!("-{days} days"));
                // A day before the year 0 gives NULL, and every date is later.
                self.sql.push(format!(
                    "(s.date <> '' AND s.date >= ifnull(strftime('%Y%m%d', 'now', 'localtime', {arg}), ''))"
                ));
            }
            Some(DateRange::DaysAgo(days)) => {
                let arg = self.arg(format!("-{days} days"));
                self.sql.push(format!(
                    "s.date = strftime('%Y%m%d', 'now', 'localtime', {arg})"
                ));
            }
            Some(DateRange::LastHours(hours)) => {
                let arg = self.arg(now - i64::from(*hours) * 3600);
                let from = format!("strftime('%Y%m%d%H%M%S', {arg}, 'unixepoch', 'localtime')");
                self.sql.push(format!(
                    "(s.date <> '' AND s.date || substr(s.time || '000000', 1, 6)
                      >= ifnull({from}, ''))"
                ));
            }
            None => {}
        }
        const HOUR: i64 = 3600;
        for (count, unit, column) in [
            (f.added_within_days, 24 * HOUR, ADDED),
            (f.opened_within_days, 24 * HOUR, "s.date_opened"),
            (f.added_within_hours, HOUR, ADDED),
            (f.opened_within_hours, HOUR, "s.date_opened"),
        ] {
            if let Some(count) = count {
                let arg = self.arg(now - i64::from(count) * unit);
                self.shown.push(format!("ifnull({column} >= {arg}, 0)"));
            }
        }
        if !f.statuses.is_empty() {
            let list: Vec<_> = f.statuses.iter().map(|s| (*s as i64).to_string()).collect();
            self.shown
                .push(format!("s.status IN ({})", list.join(", ")));
        }
        self.flag(f.has_comment, "m.comment <> ''");
        self.flag(f.locked, "m.locked <> 0");
        self.flag(
            f.has_key_images,
            "EXISTS (SELECT 1 FROM image i JOIN key_image k ON k.image = i.id WHERE i.study = m.id)",
        );
        self.end_group();
    }

    /// `None` when the album lists nothing.
    fn album(&mut self, album: &AlbumKind, id: AlbumId, now: UnixTime) -> Option<()> {
        match album {
            AlbumKind::Manual => {
                let arg = self.arg(id.0);
                self.sql.push(format!(
                    "s.id IN (SELECT study FROM album_study WHERE album = {arg})"
                ));
            }
            AlbumKind::Smart(filter) => self.filter(filter, now),
            AlbumKind::Unreadable => return None,
        }
        self.end_group();
        Some(())
    }

    fn from(&self) -> String {
        let mut sql = "FROM study s JOIN patient p ON p.id = s.patient".to_owned();
        let own = self.merged.then_some("s.merged_root IS NULL");
        let all: Vec<&str> = own
            .into_iter()
            .chain(self.shown.iter().map(String::as_str))
            .collect();
        if !all.is_empty() {
            sql += " WHERE ";
            sql += &all.join(" AND ");
        }
        if self.one_of_each_patient {
            sql = format!(
                "FROM (SELECT s.id AS latest, row_number() OVER (
                        PARTITION BY {}, CASE p.name_fold || p.id_fold WHEN '' THEN s.id END
                        ORDER BY s.date DESC, s.time DESC, s.id DESC) AS place {sql}) l
                    JOIN study s ON s.id = l.latest AND l.place = 1
                    JOIN patient p ON p.id = s.patient",
                person::GROUP
            );
        }
        sql
    }
}

/// Expression to sort by, and whether an empty value means "none".
fn sort_key(sort: StudySort) -> (&'static str, bool) {
    match sort {
        StudySort::PatientName => ("p.name_fold", true),
        StudySort::PatientId => ("p.id_fold", true),
        StudySort::BirthDate => ("p.birth_date", true),
        StudySort::StudyDate => ("s.date", true),
        StudySort::Description => ("s.description_fold", true),
        StudySort::Modality => ("s.modalities", true),
        StudySort::AccessionNumber => ("s.accession_fold", true),
        StudySort::Comment => ("s.comment_fold", true),
        StudySort::Status => ("s.status", false),
        StudySort::DateAdded => (ADDED, false),
        StudySort::DateOpened => ("s.date_opened", false),
        StudySort::ImageCount => ("(SELECT count(*) FROM image i WHERE i.study = s.id)", false),
        StudySort::SeriesCount => (
            "(SELECT count(*) FROM series e WHERE e.study = s.id)",
            false,
        ),
        StudySort::Locked => ("s.locked", false),
        StudySort::ReferringPhysician => ("s.referring COLLATE NOCASE", true),
        StudySort::Institution => ("s.institution COLLATE NOCASE", true),
        StudySort::PerformingPhysician => ("ifnull(s.performing, '') COLLATE NOCASE", true),
        StudySort::StudyId => ("ifnull(s.study_id, '') COLLATE NOCASE", true),
        StudySort::Comment2 => (MORE_COMMENTS[0], true),
        StudySort::Comment3 => (MORE_COMMENTS[1], true),
        StudySort::Comment4 => (MORE_COMMENTS[2], true),
        StudySort::Albums => (ALBUMS, true),
    }
}

pub(crate) fn album_kind(filter: Option<String>) -> AlbumKind {
    match filter {
        None => AlbumKind::Manual,
        Some(json) => match serde_json::from_str(&json) {
            Ok(filter) => AlbumKind::Smart(filter),
            Err(_) => AlbumKind::Unreadable,
        },
    }
}

pub(crate) fn count_album(
    db: &Connection,
    id: AlbumId,
    kind: &AlbumKind,
    now: UnixTime,
) -> Result<u32> {
    let mut c = Conditions::new(db, false, false)?;
    if c.album(kind, id, now).is_none() {
        return Ok(0);
    }
    let sql = format!("SELECT count(*) {}", c.from());
    Ok(db.query_row(&sql, params_from_iter(&c.args), |r| r.get(0))?)
}

/// What the filter and the album of a query ask for. `None` when the album lists nothing.
fn conditions(db: &Connection, query: &StudyQuery, now: UnixTime) -> Result<Option<Conditions>> {
    let mut c = Conditions::new(db, query.one_of_each_patient, query.separate)?;
    c.filter(&query.filter, now);
    if let Some(only) = &query.only {
        let ids: Vec<_> = only.iter().map(|id| id.0.to_string()).collect();
        c.sql.push(format!("s.id IN ({})", ids.join(", ")));
        c.end_group();
    }
    if let Some(id) = query.album {
        let filter: Option<Option<String>> = db
            .query_row("SELECT filter FROM album WHERE id = ?1", [id], |r| r.get(0))
            .optional()?;
        let Some(filter) = filter else {
            return Err(crate::Error::NotFound("album"));
        };
        if c.album(&album_kind(filter), id, now).is_none() {
            return Ok(None);
        }
    }
    Ok(Some(c))
}

/// All studies that the query finds, on all pages and in no order.
pub(crate) fn matching(db: &Connection, query: &StudyQuery, now: UnixTime) -> Result<Vec<StudyId>> {
    let Some(c) = conditions(db, query, now)? else {
        return Ok(Vec::new());
    };
    let mut ids = db.prepare_cached(&format!("SELECT s.id {}", c.from()))?;
    let ids = ids.query_map(params_from_iter(&c.args), |r| r.get(0))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

/// Frames of these studies together.
pub(crate) fn frames_of(db: &Connection, studies: &[StudyId]) -> Result<u64> {
    let mut query =
        db.prepare_cached("SELECT ifnull(sum(frames), 0) FROM image WHERE study = ?1")?;
    let mut all = 0;
    for study in &merge::with_members(db, studies)? {
        let frames: i64 = query.query_row([study], |r| r.get(0))?;
        all += frames.unsigned_abs();
    }
    Ok(all)
}

/// The study and all others of its patient, latest first. Without a name and an ID nobody knows
/// whose they are, so then it is alone.
pub(crate) fn of_patient(db: &Connection, study_id: StudyId) -> Result<Vec<StudyRow>> {
    let mut query = db.prepare_cached(
        // Of merged ones what is shown, once.
        "SELECT DISTINCT r.id FROM study t JOIN patient p ON p.id = t.patient
            JOIN study s ON s.id = t.id OR (p.name_fold || p.id_fold <> '' AND s.patient IN
                (SELECT q.id FROM patient q WHERE q.id = p.id OR q.person = p.person))
            JOIN study r ON r.id = CASE s.id WHEN t.id THEN t.id ELSE ifnull(s.merged_root, s.id) END
         WHERE t.id = ?1
         ORDER BY r.date DESC, r.time DESC, r.id DESC",
    )?;
    let ids = query.query_map([study_id], |r| r.get(0))?;
    let ids: Vec<StudyId> = ids.collect::<rusqlite::Result<_>>()?;
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        rows.extend(study(db, id)?);
    }
    Ok(rows)
}

/// See `Library::namesakes`.
pub(crate) fn namesakes(db: &Connection, patients: &[PatientId]) -> Result<Vec<PatientId>> {
    let ids: Vec<String> = patients.iter().map(|p| p.0.to_string()).collect();
    let ids = ids.join(",");
    let mut query = db.prepare(&format!(
        // All names of a person count, and none twice.
        "WITH named AS (SELECT q.name_fold AS name, {group} AS person
                FROM patient p JOIN patient q ON q.id = p.id OR q.person = p.person
                WHERE p.id IN ({ids}) AND q.name_fold <> ''),
            shared AS (SELECT p.name_fold AS name FROM patient p
                WHERE p.name_fold IN (SELECT name FROM named)
                GROUP BY p.name_fold HAVING count(DISTINCT {group}) > 1)
         SELECT p.id FROM patient p WHERE p.id IN ({ids}) AND {group} IN
            (SELECT person FROM named WHERE name IN (SELECT name FROM shared))
         ORDER BY p.id",
        group = person::GROUP
    ))?;
    let rows = query.query_map([], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn order_of(query: &StudyQuery, merged: bool) -> String {
    let (key, blank) = sort_key(query.sort);
    let key = if merged { of_all(key) } else { key.into() };
    let direction = if query.descending { "DESC" } else { "ASC" };
    let none_last = if blank {
        format!("{key} = ''")
    } else {
        format!("{key} IS NULL")
    };
    // Studies of one day by time, then the latest added first.
    let time = if query.sort == StudySort::StudyDate {
        format!("s.time {direction}, ")
    } else {
        String::new()
    };
    format!("ORDER BY {none_last}, {key} {direction}, {time}s.id {direction}")
}

/// See `Library::first_named`.
pub(crate) fn first_named(
    db: &Connection,
    query: &StudyQuery,
    typed: &str,
    now: UnixTime,
) -> Result<Option<(u32, StudyId)>> {
    let mut name = fold_words(typed);
    let Some(c) = conditions(db, query, now)?.filter(|_| !name.is_empty()) else {
        return Ok(None);
    };
    if typed.ends_with(' ') {
        name.push(' ');
    }
    let sql = format!(
        "SELECT s.id, p.name_fold {} {}",
        c.from(),
        order_of(query, c.merged)
    );
    let mut found = db.prepare(&sql)?;
    let mut found = found.query(params_from_iter(&c.args))?;
    let mut place = 0;
    while let Some(row) = found.next()? {
        // A single name is whole with the space, too.
        let own = row.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?;
        if own.starts_with(&name) || own == name.trim_end() {
            return Ok(Some((place, row.get(0)?)));
        }
        place += 1;
    }
    Ok(None)
}

/// See `Library::other_patient`.
pub(crate) fn other_patient(
    db: &Connection,
    query: &StudyQuery,
    study: StudyId,
    below: bool,
    now: UnixTime,
) -> Result<Option<StudyId>> {
    let Some(c) = conditions(db, query, now)? else {
        return Ok(None);
    };
    let sql = format!(
        "SELECT s.id, {} {} {}",
        person::GROUP,
        c.from(),
        order_of(query, c.merged)
    );
    let mut rows = db.prepare(&sql)?;
    let rows = rows.query_map(params_from_iter(&c.args), |r| Ok((r.get(0)?, r.get(1)?)))?;
    let rows: Vec<(StudyId, PatientId)> = rows.collect::<rusqlite::Result<_>>()?;
    let Some(at) = rows.iter().position(|r| r.0 == study) else {
        return Ok(None);
    };
    let other = |r: &&(StudyId, PatientId)| r.1 != rows[at].1;
    let found = if below {
        rows[at..].iter().find(other)
    } else {
        rows[..at].iter().rev().find(other)
    };
    Ok(found.map(|r| r.0))
}

pub(crate) fn studies(db: &Connection, query: &StudyQuery, now: UnixTime) -> Result<StudyPage> {
    let Some(c) = conditions(db, query, now)? else {
        return Ok(StudyPage {
            rows: Vec::new(),
            total: 0,
        });
    };
    let total = db.query_row(
        &format!("SELECT count(*) {}", c.from()),
        params_from_iter(&c.args),
        |r| r.get(0),
    )?;
    // Only ids are sorted; the rest is read for the page alone.
    let sql = format!(
        "SELECT s.id {} {} LIMIT {} OFFSET {}",
        c.from(),
        order_of(query, c.merged),
        query.limit.map_or(-1, i64::from),
        query.offset
    );
    let mut ids = db.prepare(&sql)?;
    let ids: Vec<StudyId> = ids
        .query_map(params_from_iter(&c.args), |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        rows.extend(if c.merged {
            study(db, id)?
        } else {
            separate(db, id)?
        });
    }
    Ok(StudyPage { rows, total })
}

/// With what is merged into it.
pub(crate) fn study(db: &Connection, id: StudyId) -> Result<Option<StudyRow>> {
    static SQL: LazyLock<String> = LazyLock::new(|| {
        of_all(&ROW).replace(
            "study = ?1",
            "study IN (SELECT id FROM study WHERE id = ?1 OR merged_root = ?1)",
        )
    });
    let Some(mut row) = separate(db, id)? else {
        return Ok(None);
    };
    if !merge::has_parts(db, id)? {
        return Ok(Some(row));
    }
    let mut query = db.prepare_cached(&SQL)?;
    row = query.query_row([id], study_row)?;
    let mut query = db.prepare_cached(
        "SELECT m.modalities, m.locked, m.patient <> r.patient FROM study m
         JOIN study r ON r.id = m.merged_root WHERE m.merged_root = ?1",
    )?;
    let parts = query.query_map([id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, bool>(1)?,
            r.get::<_, bool>(2)?,
        ))
    })?;
    let mut kinds: BTreeSet<String> = row.modalities.drain(..).collect();
    for part in parts {
        let (modalities, locked, other) = part?;
        kinds.extend(split(&modalities));
        row.locked |= locked;
        row.merged_patients |= other;
        row.merged_count += 1;
    }
    row.modalities = kinds.into_iter().collect();
    Ok(Some(row))
}

fn split(modalities: &str) -> impl Iterator<Item = String> {
    let all = modalities.split('\\').filter(|m| !m.is_empty());
    all.map(Into::into)
}

static ROW: LazyLock<String> = LazyLock::new(|| {
    let [two, three, four] = MORE_COMMENTS;
    format!(
        "SELECT s.id, s.uid, {person}, p.name, p.patient_id, p.birth_date, p.sex, s.date, s.time,
            s.description, s.accession, s.referring, s.institution, s.modalities,
            ifnull(s.original_added, s.date_added),
            s.date_opened, s.status, s.comment, s.locked,
            (SELECT count(*) FROM series WHERE study = s.id),
            c.images, c.frames,
            (SELECT count(*) FROM key_image k JOIN image i ON i.id = k.image WHERE i.study = s.id),
            (SELECT count(*) FROM conflict c JOIN image i ON i.id = c.image WHERE i.study = s.id),
            s.date_added, ifnull(s.performing, ''), ifnull(s.study_id, ''), {ALBUMS},
            {two}, {three}, {four},
            (SELECT count(*) - 1 FROM patient q WHERE q.person = p.person), p.id
         FROM study s JOIN patient p ON p.id = s.patient,
            (SELECT count(*) AS images, ifnull(sum(frames), 0) AS frames
             FROM image WHERE study = ?1) c
         WHERE s.id = ?1",
        person = person::ID
    )
});

/// Without what is merged into it.
pub(crate) fn separate(db: &Connection, id: StudyId) -> Result<Option<StudyRow>> {
    let mut query = db.prepare_cached(&ROW)?;
    Ok(query.query_row([id], study_row).optional()?)
}

/// Oldest first.
pub(crate) fn studies_by_uid(db: &Connection, uid: &str) -> Result<Vec<StudyRow>> {
    // The key is the UID when there is one, and it has an index.
    let mut query =
        db.prepare_cached("SELECT id FROM study WHERE key = ?1 AND uid = ?1 ORDER BY id")?;
    let ids = query.query_map([uid], |r| r.get(0))?;
    let ids: Vec<StudyId> = ids.collect::<rusqlite::Result<_>>()?;
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        rows.extend(study(db, id)?);
    }
    Ok(rows)
}

fn study_row(r: &Row) -> rusqlite::Result<StudyRow> {
    let modalities: String = r.get(13)?;
    let status: u32 = r.get(16)?;
    Ok(StudyRow {
        id: r.get(0)?,
        study_instance_uid: r.get(1)?,
        patient: r.get(2)?,
        patient_name: r.get(3)?,
        patient_id: r.get(4)?,
        patient_birth_date: r.get(5)?,
        patient_sex: r.get(6)?,
        study_date: r.get(7)?,
        study_time: r.get(8)?,
        description: r.get(9)?,
        accession_number: r.get(10)?,
        referring_physician: r.get(11)?,
        institution: r.get(12)?,
        modalities: split(&modalities).collect(),
        date_added: r.get(14)?,
        date_opened: r.get(15)?,
        status: StudyStatus::ALL
            .get(status as usize)
            .copied()
            .unwrap_or_default(),
        comment: r.get(17)?,
        locked: r.get(18)?,
        series_count: r.get(19)?,
        image_count: r.get(20)?,
        frame_count: r.get(21)?,
        key_image_count: r.get(22)?,
        conflict_count: r.get(23)?,
        date_arrived: r.get(24)?,
        performing_physician: r.get(25)?,
        study_id: r.get(26)?,
        albums: r.get(27)?,
        more_comments: [r.get(28)?, r.get(29)?, r.get(30)?],
        merged_count: 0,
        merged_patients: false,
        // Without a number nothing is counted.
        other_spellings: r.get::<_, i64>(31)?.max(0) as u32,
        patient_in_files: r.get(32)?,
    })
}
