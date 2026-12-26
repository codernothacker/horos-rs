//! Measurements in the patient, which belong to a study and to no image.

use std::collections::HashSet;

use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::inner::now;
use crate::library::Library;
use crate::model::{Sight, SpaceMeasure, SpaceShape, StudyId};
use crate::{merge, parse};

fn is_valid(m: &SpaceMeasure) -> bool {
    let possible = m.shape.map_or(1..=3, SpaceShape::points);
    possible.contains(&m.points.len())
        && m.points.iter().flatten().all(|v| v.is_finite())
        && m.slab.is_finite()
        && m.slab >= 0.0
        && m.name.len() <= LONGEST_NAME
        && m.sight.as_ref().is_none_or(|s| {
            s.reach.len() == m.points.len()
                && s.reach.iter().flatten().flatten().all(|v| v.is_finite())
        })
}

/// Bytes.
const LONGEST_NAME: usize = 1024;

/// Three numbers behind the points of a measurement that has a [`More`]. They are no place, so
/// that a program that does not know about it leaves the measurement out and does not show it
/// without what has to be known.
const MARK: [u8; 24] = [0xFF; 24];

/// What not every measurement has, behind its points.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct More {
    name: String,
    sight: Option<Sight>,
    shape: Option<SpaceShape>,
    /// Of a shape. Nothing is in front of the mark then, so that a program that does not know
    /// shapes shows none, and never a rectangle as something else. As bits, because a number in
    /// JSON may come back a little different.
    points: Vec<[u64; 3]>,
}

/// `None` for something that a newer program has written.
fn read(bytes: &[u8]) -> Option<(Vec<[f64; 3]>, More)> {
    let places = bytes.chunks(MARK.len());
    let known = places.take_while(|c| **c != MARK).count() * MARK.len();
    let (points, more) = bytes.split_at(known.min(bytes.len()));
    let mut more = match more.get(MARK.len()..) {
        Some(more) => serde_json::from_slice(more).ok()?,
        None => More::default(),
    };
    let (values, _) = points.as_chunks::<8>();
    let values: Vec<f64> = values.iter().map(|b| f64::from_le_bytes(*b)).collect();
    let points = match more.shape {
        Some(_) => {
            let bits = std::mem::take(&mut more.points).into_iter();
            bits.map(|p| p.map(f64::from_bits)).collect()
        }
        None => values.as_chunks::<3>().0.to_vec(),
    };
    Some((points, more))
}

fn written(m: &SpaceMeasure) -> Result<Vec<u8>> {
    let shaped = m.shape.is_some();
    let before = if shaped { &[][..] } else { &m.points };
    let values = before.iter().flatten();
    let mut bytes: Vec<u8> = values.flat_map(|v| v.to_le_bytes()).collect();
    if !m.name.is_empty() || m.sight.is_some() || shaped {
        let more = More {
            name: m.name.clone(),
            sight: m.sight.clone(),
            shape: m.shape,
            points: match shaped {
                true => m.points.iter().map(|p| p.map(f64::to_bits)).collect(),
                false => Vec::new(),
            },
        };
        let more = serde_json::to_vec(&more);
        bytes.extend(MARK);
        bytes.extend(more.map_err(|_| Error::NotFound("place of a measurement"))?);
    }
    Ok(bytes)
}

impl Library {
    /// The oldest first.
    pub fn space_measures(&self, study: StudyId) -> Result<Vec<SpaceMeasure>> {
        let db = self.inner.read();
        let mut query = db.prepare_cached(
            "SELECT uid, space, points, slab, phase FROM space_measure
             WHERE study IN (SELECT id FROM study WHERE id = ?1 OR merged_root = ?1)
             ORDER BY date, id",
        )?;
        let rows = query.query_map([study], |r| {
            let Some((points, more)) = read(&r.get::<_, Vec<u8>>(2)?) else {
                return Ok(None);
            };
            Ok(Some(SpaceMeasure {
                uid: r.get(0)?,
                space: r.get(1)?,
                points,
                slab: r.get(3)?,
                phase: r.get(4)?,
                name: more.name,
                sight: more.sight,
                shape: more.shape,
            }))
        })?;
        let all = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(all.into_iter().flatten().filter(is_valid).collect())
    }

    /// Adds these measurements to a study, or moves those that it has, and removes others by
    /// their UIDs. All of it or nothing.
    pub fn change_space_measures(
        &self,
        study: StudyId,
        put: &[SpaceMeasure],
        remove: &[String],
    ) -> Result<()> {
        if !put.iter().all(is_valid) {
            return Err(Error::NotFound("place of a measurement"));
        }
        let owners = self.owners(study, put)?;
        self.inner.write(|tx| {
            let known = "SELECT EXISTS (SELECT 1 FROM study WHERE id = ?1)";
            if !tx.query_row(known, [study], |r| r.get(0))? {
                return Err(Error::NotFound("study"));
            }
            for uid in remove {
                tx.execute(
                    "DELETE FROM space_measure WHERE uid = ?1 AND study IN
                        (SELECT id FROM study WHERE id = ?2 OR merged_root = ?2)",
                    params![uid, study],
                )?;
            }
            for (m, study) in put.iter().zip(&owners) {
                let points = written(m)?;
                tx.execute(
                    "INSERT INTO space_measure (uid, study, space, points, slab, phase, date)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT (uid) DO UPDATE SET
                        points = excluded.points, slab = excluded.slab, phase = excluded.phase",
                    params![m.uid, study, m.space, points, m.slab, m.phase, now()],
                )?;
            }
            Ok(())
        })
    }

    /// The study that each belongs to. Of merged ones it is that whose images have the
    /// coordinate system, so that it stays with them when they are parted again.
    fn owners(&self, study: StudyId, put: &[SpaceMeasure]) -> Result<Vec<StudyId>> {
        let files = {
            let db = self.inner.read();
            if put.is_empty() || !merge::has_parts(&db, study)? {
                return Ok(vec![study; put.len()]);
            }
            drop(db);
            self.study_files(study)?
        };
        // One image of each series is enough.
        let mut seen = HashSet::new();
        let mut found: Vec<(StudyId, String)> = Vec::new();
        for file in files.iter().filter(|f| f.has_pixels) {
            if put.iter().all(|m| found.iter().any(|f| f.1 == m.space)) {
                break;
            }
            if seen.insert(file.series) {
                found.push((file.study, parse::space(&file.path)));
            }
        }
        let owner = |m: &SpaceMeasure| found.iter().find(|f| f.1 == m.space).map(|f| f.0);
        Ok(put.iter().map(|m| owner(m).unwrap_or(study)).collect())
    }
}
