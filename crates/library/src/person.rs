//! Patients that are one person although their studies carry different names or IDs, see
//! [`crate::Library::join_patients`].
//!
//! Only the database knows of it: `patient.person` has the same number for all of them. The
//! rows of the patients stay as the files say, so an import finds them by their own identity,
//! each study keeps its own name and ID, and undoing it is taking the number away. What goes
//! to others is made of the files, or of the row of the study's own patient, and never of the
//! others.
//!
//! As with merged studies, the links are in a file beside the database as well, for when the
//! database is lost, and it never has a link that the database does not have.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::error::{Error, Result};
use crate::inner::{Inner, expect_study};
use crate::model::{PatientId, Spelling, StudyId};
use crate::sound;

const FILE: &str = "library.patients";

/// The number that all studies of the person of the patient `p` have. That of the oldest row.
pub(crate) const ID: &str = "CASE WHEN p.person IS NULL THEN p.id
    ELSE (SELECT min(q.id) FROM patient q WHERE q.person = p.person) END";

/// To compare within one query, where the number does not matter. Never that of a patient.
pub(crate) const GROUP: &str = "ifnull(-p.person, p.id)";

fn of(db: &Connection, study: StudyId) -> Result<PatientId> {
    expect_study(db, study)?;
    Ok(
        db.query_row("SELECT patient FROM study WHERE id = ?1", [study], |r| {
            r.get(0)
        })?,
    )
}

/// This patient and all that are the same person.
fn all(db: &Connection, patient: PatientId) -> Result<Vec<PatientId>> {
    let mut query = db.prepare_cached(
        "SELECT q.id FROM patient p JOIN patient q ON q.id = p.id OR q.person = p.person
         WHERE p.id = ?1 ORDER BY q.id",
    )?;
    let ids = query.query_map([patient], |r| r.get(0))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

fn spelling(db: &Connection, patient: PatientId) -> Result<Spelling> {
    let sql = "SELECT p.id, p.name, p.patient_id, p.birth_date, p.sex,
            (SELECT count(*) FROM study s WHERE s.patient = p.id)
         FROM patient p WHERE p.id = ?1";
    let row = db.prepare_cached(sql)?.query_row([patient], |r| {
        Ok(Spelling {
            patient: r.get(0)?,
            name: r.get(1)?,
            patient_id: r.get(2)?,
            birth_date: r.get(3)?,
            sex: r.get(4)?,
            studies: r.get(5)?,
        })
    });
    row.optional()?.ok_or(Error::NotFound("patient"))
}

/// That of the study first.
pub(crate) fn spellings(db: &Connection, study: StudyId) -> Result<Vec<Spelling>> {
    let own = of(db, study)?;
    let mut found = all(db, own)?;
    found.sort_by_key(|p| (*p != own, p.0));
    found.into_iter().map(|p| spelling(db, p)).collect()
}

/// Others that may be the person of this study: with the same ID or the same day of birth, and
/// a name that sounds alike. Each with all of its spellings.
pub(crate) fn candidates(
    db: &Connection,
    study: StudyId,
    most: usize,
) -> Result<Vec<Vec<Spelling>>> {
    let own = of(db, study)?;
    let mut known = all(db, own)?;
    let mut query = db.prepare_cached(
        "SELECT q.id, q.id_fold = p.id_fold AND trim(p.id_fold) <> '',
            q.birth_date = p.birth_date AND p.birth_date <> '', p.name_fold, q.name_fold
         FROM patient p, patient q
         WHERE p.id = ?1 AND q.id <> p.id AND q.name_fold || q.id_fold <> ''
            AND (q.id_fold = p.id_fold OR q.birth_date = p.birth_date)",
    )?;
    let rows = query.query_map([own], |r| {
        let (a, b): (String, String) = (r.get(3)?, r.get(4)?);
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, sound::alike(&a, &b)))
    })?;
    let mut found: Vec<(u8, PatientId)> = Vec::new();
    for row in rows {
        let (id, same_id, same_birth, alike): (PatientId, bool, bool, bool) = row?;
        let points = u8::from(same_id) + u8::from(same_birth) + u8::from(alike);
        if points >= 2 {
            found.push((points, id));
        }
    }
    found.sort_by_key(|(points, id)| (std::cmp::Reverse(*points), id.0));
    let mut out = Vec::new();
    for (_, patient) in found {
        if out.len() < most && !known.contains(&patient) {
            let whole = all(db, patient)?;
            out.push(
                whole
                    .iter()
                    .map(|p| spelling(db, *p))
                    .collect::<Result<_>>()?,
            );
            known.extend(whole);
        }
    }
    Ok(out)
}

pub(crate) fn join(library: &Inner, patients: &[PatientId]) -> Result<()> {
    library.write(|tx| {
        let mut whole = Vec::new();
        let mut persons = 0;
        for patient in patients {
            let named: Option<bool> = tx
                .query_row(
                    "SELECT trim(name_fold || id_fold) <> '' FROM patient WHERE id = ?1",
                    [patient],
                    |r| r.get(0),
                )
                .optional()?;
            if !named.ok_or(Error::NotFound("patient"))? {
                return Err(Error::Nameless);
            }
            if !whole.contains(patient) {
                whole.extend(all(tx, *patient)?);
                persons += 1;
            }
        }
        if persons < 2 {
            return Err(Error::NothingToJoin);
        }
        if whole.iter().any(|p| !patients.contains(p)) {
            return Err(Error::MoreSpellings);
        }
        // A new one, as an old one may still be that of others.
        let sql = "SELECT ifnull(max(person), 0) + 1 FROM patient";
        let person: i64 = tx.query_row(sql, [], |r| r.get(0))?;
        for patient in whole {
            tx.execute(
                "UPDATE patient SET person = ?2 WHERE id = ?1",
                params![patient, person],
            )?;
        }
        Ok(())
    })?;
    note(library);
    Ok(())
}

pub(crate) fn part(library: &Inner, patient: PatientId) -> Result<()> {
    let done = library.write(|tx| {
        spelling(tx, patient)?;
        tx.execute("UPDATE patient SET person = NULL WHERE id = ?1", [patient])?;
        mend(tx)?;
        write(library, &links(tx)?).map_err(Error::io("note which patients are one person"))
    });
    if done.is_err() {
        note(library);
    }
    done
}

/// Nobody is one person with nobody.
pub(crate) fn mend(db: &Connection) -> Result<()> {
    db.execute(
        "UPDATE patient SET person = NULL WHERE person IN
            (SELECT person FROM patient WHERE person IS NOT NULL
             GROUP BY person HAVING count(*) = 1)",
        [],
    )?;
    Ok(())
}

// The file beside the database

/// The keys of the patients of each person.
type Links = Vec<Vec<String>>;

fn links(db: &Connection) -> Result<Links> {
    let mut query =
        db.prepare("SELECT person, key FROM patient WHERE person IS NOT NULL ORDER BY person, id")?;
    let rows = query.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get(1)?)))?;
    let mut links = Links::new();
    let mut last = None;
    for row in rows {
        let (person, key) = row?;
        if last != Some(person) {
            links.push(Vec::new());
            last = Some(person);
        }
        if let Some(keys) = links.last_mut() {
            keys.push(key);
        }
    }
    Ok(links)
}

fn read(root: &Path) -> Option<Links> {
    let bytes = std::fs::read(root.join(FILE)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write(library: &Inner, links: &Links) -> std::io::Result<()> {
    let path = library.root.join(FILE);
    if read(&library.root).unwrap_or_default() == *links && (path.exists() || links.is_empty()) {
        return Ok(());
    }
    library.write_cache(&path, &serde_json::to_vec(links)?)
}

/// As for merged studies: if it fails, it is tried again with the next change and when the
/// library is opened.
pub(crate) fn note(library: &Inner) {
    let links = links(&library.read());
    if let Ok(links) = links {
        let _ = write(library, &links);
    }
}

/// For a database that is made again: exactly the links that the file has. Without a file it
/// stays as it is.
pub(crate) fn restore(db: &Connection, root: &Path) -> Result<()> {
    let Some(links) = read(root) else {
        return Ok(());
    };
    db.execute("UPDATE patient SET person = NULL", [])?;
    for (person, keys) in links.iter().enumerate() {
        for key in keys {
            // Whatever the file says, nobody is two persons.
            db.prepare_cached(
                "UPDATE patient SET person = ?2 WHERE key = ?1 AND person IS NULL
                    AND trim(name_fold || id_fold) <> ''",
            )?
            .execute(params![key, person as i64 + 1])?;
        }
    }
    mend(db)
}
